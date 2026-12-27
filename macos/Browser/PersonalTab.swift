import AppKit
import Combine
import Darwin
import Foundation

@MainActor
final class HelixPersonalTab: ObservableObject {
    private let preference = "HelixChromeTabEnabled"
    @Published private(set) var registered = false
    @Published private(set) var site: String?
    @Published private(set) var notice = ""

    private struct Link {
        let tab: String
        let lease: String
        let origin: String
        var handle: String { "\(tab):\(lease)" }
    }

    private var link: Link?
    private var listener: DispatchSourceRead?
    private var channel: DispatchSourceRead?
    private var writable: DispatchSourceWrite?
    private var buffer = Data()
    private var pending: (id: String, reply: CheckedContinuation<[String: Any], Never>)?

    private var manifestURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Google/Chrome/NativeMessagingHosts")
            .appendingPathComponent(HelixTabWire.name + ".json")
    }

    private var host: URL {
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/\(HelixTabWire.helper)")
    }

    private func manifest() throws -> Data {
        let data: [String: Any] = ["name": HelixTabWire.name, "description": "Helix selected tab",
            "path": host.path, "type": "stdio", "allowed_origins": [HelixTabWire.origin]]
        return try JSONSerialization.data(withJSONObject: data, options: [.sortedKeys])
    }

    init() {
        #if !HELIX_UI_TESTING
        if UserDefaults.standard.bool(forKey: preference) {
            registered = true
            do {
                guard try Data(contentsOf: manifestURL) == manifest() else {
                    throw HelixBrowserError("The Chrome host registration changed. Check the app location.")
                }
                try listen()
            } catch { notice = error.localizedDescription }
        }
        #endif
    }

    // Only the Settings button can write or remove Chrome's user-level host manifest.
    func register(_ enable: Bool) {
        #if HELIX_UI_TESTING
        notice = "Chrome registration is unavailable in test mode."
        #else
        do {
            let manager = FileManager.default
            let body = try manifest()
            let path = manifestURL.path
            if manager.fileExists(atPath: path), try Data(contentsOf: manifestURL) != body {
                throw HelixBrowserError("Another registration uses this name. Check Chrome’s native messaging hosts.")
            }
            if enable {
                guard manager.isExecutableFile(atPath: host.path) else { throw HelixBrowserError("Rebuild Helix with the Chrome helper.") }
                try manager.createDirectory(at: manifestURL.deletingLastPathComponent(), withIntermediateDirectories: true)
                if !manager.fileExists(atPath: path) { try body.write(to: manifestURL, options: .withoutOverwriting) }
                try listen()
            } else {
                disconnect()
                listener?.cancel()
                listener = nil
                if manager.fileExists(atPath: path) { try manager.removeItem(at: manifestURL) }
            }
            registered = enable
            UserDefaults.standard.set(enable, forKey: preference)
            notice = enable ? "Load the extension and click it on the tab you want to share." : "Chrome access is off."
        } catch { notice = error.localizedDescription }
        #endif
    }

    func reveal() {
        if let url = Bundle.main.resourceURL?.appendingPathComponent("HelixTab") {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }

    private func listen() throws {
        guard listener == nil else { return }
        let path = HelixTabWire.socketPath
        let dir = URL(fileURLWithPath: path).deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        var info = stat()
        guard lstat(dir.path, &info) == 0, info.st_uid == geteuid(),
              info.st_mode & S_IFMT == S_IFDIR, info.st_mode & 0o077 == 0 else { throw HelixTabWire.Failure.endpoint }
        if lstat(path, &info) == 0 {
            guard info.st_mode & S_IFMT == S_IFSOCK, info.st_uid == geteuid() else { throw HelixTabWire.Failure.endpoint }
            let check = try HelixTabWire.socket()
            defer { Darwin.close(check) }
            guard try HelixTabWire.address(path, { connect(check, $0, $1) }) != 0,
                  errno == ECONNREFUSED, unlink(path) == 0 else { throw HelixTabWire.Failure.endpoint }
        }
        let fd = try HelixTabWire.socket()
        do {
            guard try HelixTabWire.address(path, { bind(fd, $0, $1) }) == 0,
                  Darwin.listen(fd, 1) == 0, fcntl(fd, F_SETFL, O_NONBLOCK) == 0 else { throw HelixTabWire.Failure.endpoint }
        } catch { Darwin.close(fd); throw error }
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: .main)
        source.setEventHandler { [weak self] in self?.acceptHost(fd) }
        source.setCancelHandler { Darwin.close(fd); unlink(path) }
        listener = source
        source.resume()
    }

    private func acceptHost(_ fd: Int32) {
        let socket = Darwin.accept(fd, nil, nil)
        guard socket >= 0 else { return }
        do { try attach(socket, host: host) } catch { Darwin.close(socket) }
    }

    #if HELIX_UI_TESTING
    func attachFixture(_ socket: Int32) throws {
        guard let executable = Bundle.main.executableURL else { throw HelixTabWire.Failure.identity }
        try attach(socket, host: executable)
    }
    #endif

    private func attach(_ socket: Int32, host: URL) throws {
        try HelixTabWire.verify(socket, peer: host)
        guard fcntl(socket, F_SETFL, O_NONBLOCK) == 0 else { throw HelixTabWire.Failure.endpoint }
        _ = fcntl(socket, F_SETFD, FD_CLOEXEC)
        disconnect()
        let source = DispatchSource.makeReadSource(fileDescriptor: socket, queue: .main)
        source.setEventHandler { [weak self] in self?.receive(socket) }
        source.setCancelHandler { Darwin.close(socket) }
        channel = source
        source.resume()
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in
            if self?.channel?.handle == UInt(socket) && self?.link == nil { self?.disconnect() }
        }
    }

    private func receive(_ socket: Int32) {
        guard channel?.handle == UInt(socket) else { return }
        var bytes = [UInt8](repeating: 0, count: 65_536)
        let count = Darwin.read(socket, &bytes, bytes.count)
        if count < 0 && (errno == EAGAIN || errno == EINTR) { return }
        guard count > 0 else { disconnect(); return }
        buffer.append(contentsOf: bytes.prefix(count))
        do {
            while buffer.count >= 4 {
                let length = try HelixTabWire.decodeLength(buffer)
                guard buffer.count >= length + 4 else { break }
                let payload = buffer.dropFirst(4).prefix(length)
                guard let message = try JSONSerialization.jsonObject(with: payload) as? [String: Any]
                    else { throw HelixTabWire.Failure.frame }
                buffer.removeFirst(length + 4)
                try consume(message)
            }
        } catch { disconnect() }
    }

    private func consume(_ message: [String: Any]) throws {
        guard let tab = message["tab"] as? String, let number = Int(tab), number > 0,
              let lease = message["lease"] as? String, UUID(uuidString: lease) != nil else { throw HelixTabWire.Failure.frame }
        let origin = try HelixBrowserSafety.requireOrigin(message)
        if let link {
            guard link.tab == tab, link.lease == lease else { throw HelixTabWire.Failure.frame }
            if message["kind"] as? String == "navigated" {
                self.link = Link(tab: tab, lease: lease, origin: origin)
                site = origin
                return
            }
            guard message["kind"] as? String == "result", link.origin == origin,
                  let pending, message["id"] as? String == pending.id,
                  let result = message["result"] as? [String: Any], result["ok"] is Bool else { throw HelixTabWire.Failure.frame }
            self.pending = nil
            pending.reply.resume(returning: result)
        } else {
            guard message["kind"] as? String == "attach", message["extension"] as? String == HelixTabWire.extensionID
                else { throw HelixTabWire.Failure.identity }
            link = Link(tab: tab, lease: lease, origin: origin)
            site = origin
        }
    }

    /// A local socket takes about 8 KB at a time, less than one long text.
    /// Wait for the helper to read the rest without holding up the interface.
    private func send(_ data: Data, to socket: Int32, for id: String) {
        guard channel?.handle == UInt(socket), pending?.id == id else { return }
        var rest = data[...]
        while !rest.isEmpty {
            let sent = rest.withUnsafeBytes { Darwin.send(socket, $0.baseAddress!, $0.count, MSG_NOSIGNAL) }
            if sent > 0 { rest = rest.dropFirst(sent); continue }
            if sent < 0 && errno == EINTR { continue }
            guard sent < 0 && (errno == EAGAIN || errno == ENOBUFS) else { disconnect(); return }
            // The read source owns the socket and may close it on disconnect.
            // Give this one-shot write notification its own descriptor.
            let fd = fcntl(socket, F_DUPFD_CLOEXEC, 0)
            guard fd >= 0 else { disconnect(); return }
            let remaining = rest
            let source = DispatchSource.makeWriteSource(fileDescriptor: fd, queue: .main)
            source.setCancelHandler { Darwin.close(fd) }
            source.setEventHandler { [weak self] in
                guard let self, self.writable?.handle == UInt(fd) else { return }
                self.writable?.cancel()
                self.writable = nil
                self.send(remaining, to: socket, for: id)
            }
            writable = source
            source.resume()
            return
        }
    }

    func disconnect() {
        writable?.cancel()
        writable = nil
        if let channel { shutdown(Int32(channel.handle), SHUT_RDWR); channel.cancel() }
        channel = nil
        link = nil
        site = nil
        buffer = Data()
        pending?.reply.resume(returning: ["ok": false, "error": "Tab disconnected. Check the page before trying again.",
                                         "outcome_unknown": true])
        pending = nil
    }

    func run(_ action: String, request: [String: Any]) async throws -> [String: Any] {
        guard let channel, let link else {
            throw HelixBrowserError("Click the Helix extension on the intended tab first.")
        }
        if action == "status" { return ["ok": true, "tab": link.handle, "origin": link.origin] }
        guard link.handle == request["tab"] as? String else { throw HelixBrowserError("This tab is no longer shared.") }
        if action == "disconnect" { disconnect(); return ["ok": true] }
        guard pending == nil, ["read", "click", "type", "scroll"].contains(action)
            else { throw HelixBrowserError("This action is unavailable on a shared tab.") }
        let id = UUID().uuidString
        var message: [String: Any] = ["id": id, "kind": "request", "action": action,
            "tab": link.tab, "lease": link.lease, "origin": link.origin]
        for key in ["dy", "element", "text"] { message[key] = request[key] }
        let data = try HelixTabWire.frame(message)
        return await withCheckedContinuation { continuation in
            pending = (id, continuation)
            send(data, to: Int32(channel.handle), for: id)
            DispatchQueue.main.asyncAfter(deadline: .now() + 12) { [weak self] in
                if self?.pending?.id == id { self?.disconnect() }
            }
        }
    }
}
