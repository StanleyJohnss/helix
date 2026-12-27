import CryptoKit
import Darwin
import Foundation

/// Each command and the live subscription have their own socket, so a large response cannot block Stop.
@MainActor
final class Transport {
    #if HELIX_UI_TESTING
    private static let fixtureRoot: URL? = {
        let environment = ProcessInfo.processInfo.environment
        guard environment["HELIX_FIXTURE"] == "1",
              let path = environment["HELIX_HOME"], path.hasPrefix("/") else { return nil }
        let candidate = URL(fileURLWithPath: path, isDirectory: true).standardizedFileURL.resolvingSymlinksInPath()
        let bases = [FileManager.default.temporaryDirectory, URL(fileURLWithPath: "/tmp", isDirectory: true)]
        let inTemporaryDirectory = bases.contains {
            candidate.path.hasPrefix($0.standardizedFileURL.resolvingSymlinksInPath().path + "/")
        }
        var attributes = stat()
        guard inTemporaryDirectory, stat(candidate.path, &attributes) == 0, attributes.st_uid == geteuid(),
              attributes.st_mode & S_IFMT == S_IFDIR, attributes.st_mode & 0o077 == 0 else { return nil }
        return candidate
    }()
    // Never allow a misconfigured fixture to touch real account data.
    static let validFixture = fixtureRoot != nil
    static let root = fixtureRoot ?? URL(fileURLWithPath: "/dev/null")
    #else
    static let root = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("org.helix.desktop", isDirectory: true)
    #endif

    private let service = Bundle.main.bundleURL
        .appendingPathComponent("Contents/MacOS/helix-service")
    private let paths = LocalPaths()
    private let lease: Result<Int32, LinkError>
    private var stopped = false
    private var generation = 0
    private var launched: ContinuousClock.Instant?
    private var broker: Task<Void, Never>?
    private var visible = false

    // Hiding the window must not interrupt broker delivery or launch a service.
    func windowVisible(_ value: Bool) {
        guard value != visible else { return }
        visible = value
        guard broker != nil, !stopped else { return }
        let hint = visibilityHint
        Task { _ = try? await exchange("broker.visibility", hint) }
    }

    private var visibilityHint: [String: Any] {
        ["visible": visible, "uptime_ns": DispatchTime.now().uptimeNanoseconds]
    }
    private var pending: [String: (owner: String, task: Task<Void, Never>)] = [:]
    private var owners = Set<String>()

    var otherInterface: Bool {
        if case .failure(.anotherInterface) = lease { return true }
        return false
    }

    init() {
        #if HELIX_UI_TESTING
        if !Self.validFixture || ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"] == nil {
            lease = .success(-1)
            return
        }
        #endif
        lease = Self.acquireLease()
    }

    /// Only one UI may consume browser commands. Otherwise a second process could
    /// receive a cancellation intended for the window performing the action.
    private static func acquireLease() -> Result<Int32, LinkError> {
        guard mkdir(root.path, 0o700) == 0 || errno == EEXIST else { return .failure(.storage) }
        let directory = open(root.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard directory >= 0 else { return .failure(.storage) }
        defer { close(directory) }
        var info = stat()
        guard fstat(directory, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            return .failure(.storage)
        }
        let flags = O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK
        let fd = openat(directory, "interface.lock", flags, 0o600)
        guard fd >= 0 else { return .failure(.storage) }
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & S_IFMT == S_IFREG,
              info.st_mode & 0o077 == 0, info.st_nlink == 1 else {
            close(fd)
            return .failure(.storage)
        }
        if flock(fd, LOCK_EX | LOCK_NB) != 0 {
            let busy = errno == EWOULDBLOCK
            close(fd)
            return .failure(busy ? .anotherInterface : .storage)
        }
        return .success(fd)
    }

    func start() {
        guard stopped else { return }
        stopped = false
        launched = nil
        generation += 1
    }

    /// Gate requests while the user is unregistering the agent. In-flight startup retries
    /// must not launch a replacement on the first missing socket.
    func suspend() {
        guard !stopped else { return }
        stopped = true
        generation += 1
        stopBroker()
    }

    // The replacement is launched by macOS with a fresh process identity. Stop
    // consuming browser requests before allowing it to take the interface lock.
    var canRelaunch: Bool {
        !stopped && pending.isEmpty && HelixBrowserBroker.shared.owner == nil
    }

    func yieldInterface() throws {
        guard canRelaunch, case let .success(fd) = lease, fd >= 0 else { throw LinkError.storage }
        suspend()
        guard flock(fd, LOCK_UN) == 0 else {
            start()
            throw LinkError.storage
        }
    }

    func recoverInterface() -> Bool {
        guard case let .success(fd) = lease, flock(fd, LOCK_EX | LOCK_NB) == 0 else { return false }
        start()
        return true
    }

    /// Reporting the current login session must never start or register a service.
    func serviceRunning() async -> Bool {
        guard !stopped, case .success = lease else { return false }
        let session = generation
        let reply = try? await exchange("service.status", [:]) as? [String: Any]
        return session == generation && !stopped && reply?["running"] as? Bool == true
    }

    /// Visiting Background must never start a stopped service, even when it
    /// disappears between the connection probe and the settings read.
    func remoteStatus(waitingFor pairID: String? = nil) async throws -> Any {
        guard !stopped else { throw LinkError.stopped }
        if case let .failure(error) = lease { throw error }
        let session = generation
        let value = try await exchange(pairID == nil ? "remote.get" : "remote.wait",
                                       pairID.map { ["pair_id": $0] } ?? [:])
        guard session == generation, !stopped else { throw LinkError.stopped }
        return value
    }

    /// The service went away, for example for a restart. It refused nothing.
    static func lostContact(_ error: Error) -> Bool {
        switch error {
        case LinkError.absent, LinkError.disconnected: true
        default: false
        }
    }

    /// The service said no, or the command never reached it.
    static func refused(_ error: Error) -> Bool {
        switch error {
        case LinkError.service, LinkError.absent, LinkError.peer, LinkError.size, LinkError.launch: true
        default: false
        }
    }

    func send(_ cmd: String, _ args: [String: Any] = [:]) async throws -> Any {
        #if HELIX_UI_TESTING
        guard Self.validFixture else {
            throw LinkError.service("This test build needs HELIX_FIXTURE=1 and HELIX_HOME set to a private temporary directory.")
        }
        #endif
        if case let .failure(error) = lease { throw error }
        let stopping = cmd == "stop"
        guard !stopped || stopping else { throw LinkError.stopped }
        if stopping { suspend() }
        let session = generation
        let id = UUID().uuidString.lowercased()
        let retryUntil = ContinuousClock.now.advanced(by: .seconds(15))
        var delay = 40
        while true {
            try Task.checkCancellation()
            guard session == generation else { throw LinkError.stopped }
            do {
                let data = try await exchange(cmd, args, id: id)
                guard session == generation else { throw LinkError.stopped }
                if !stopping { startBroker() }
                return data
            } catch LinkError.absent {
                // connect() failed. No command has reached a service. Never resend after writing.
                if stopping { return [String: Any]() }
                try Task.checkCancellation()
                guard !stopped, session == generation else { throw LinkError.stopped }
                guard ContinuousClock.now < retryUntil else { throw LinkError.absent }
                if launched.map({ $0.duration(to: .now) > .seconds(15) }) ?? true {
                    try launch()
                }
                try await Task.sleep(for: .milliseconds(delay))
                delay = min(400, delay * 2)
            }
        }
    }

    /// The answer to a request that changes nothing, if it comes at once. The
    /// caller blocks the main thread for no longer than `limit` and asks again
    /// with `send` when there is no answer.
    func sendNow(_ cmd: String, _ args: [String: Any], within limit: DispatchTimeInterval) -> Any? {
        #if HELIX_UI_TESTING
        guard Self.validFixture else { return nil }
        #endif
        guard !stopped, case .success = lease else { return nil }
        final class Reply: @unchecked Sendable { var value: Any? }
        let wire = LocalWire(root: Self.root, executable: service, paths: paths), reply = Reply()
        let done = DispatchSemaphore(value: 0)
        DispatchQueue.global(qos: .userInteractive).async {
            reply.value = try? wire.finish(wire.request(cmd, args, id: UUID().uuidString.lowercased()))
            done.signal()
        }
        guard done.wait(timeout: .now() + limit) == .success else {
            wire.cancel()
            return nil
        }
        return reply.value
    }

    /// Preserve the user's toolchain and proxy settings across a service start
    /// or interface restart. Only the updater can request a pending migration.
    static var launchEnvironment: [String: String] {
        var env = ProcessInfo.processInfo.environment
        env["HELIX_UPDATE_PENDING"] = nil
        env["HELIX_UI_SMOKE"] = nil
        #if HELIX_UI_TESTING
        env["HELIX_FIXTURE"] = "1"
        env["HELIX_HOME"] = root.path
        env["HOME"] = root.path
        #endif
        return env
    }

    private func launch() throws {
        let process = Process()
        guard let file = try? service.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              file.isRegularFile == true, file.isSymbolicLink != true else { throw LinkError.launch }
        process.executableURL = service
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        process.currentDirectoryURL = FileManager.default.homeDirectoryForCurrentUser
        process.environment = Self.launchEnvironment
        do { try process.run() } catch { throw LinkError.launch }
        launched = .now
    }

    /// A snapshot starts the service and completes the update handshake first.
    /// Never relaunch it here or resume a stream from an old service instance.
    func subscribe(thread: String?, receive: ([HelixPush]) async throws -> Void) async throws {
        guard !stopped, case .success = lease else { throw LinkError.stopped }
        let session = generation
        let wire = LocalWire(root: Self.root, executable: service, paths: paths)
        let stream = AsyncThrowingStream<[HelixPush], Error>(bufferingPolicy: .bufferingOldest(4)) { output in
            output.onTermination = { [weak wire] _ in wire?.cancel() }
            wire.subscribe(thread: thread, output: output)
        }
        defer { wire.cancel() }
        try await withTaskCancellationHandler {
            for try await batch in stream {
                try Task.checkCancellation()
                guard session == generation, !stopped else { throw LinkError.stopped }
                try await receive(batch)
            }
            throw LinkError.disconnected
        } onCancel: { wire.cancel() }
    }

    private func exchange(_ cmd: String, _ args: [String: Any], id: String = UUID().uuidString.lowercased()) async throws -> Any {
        let wire = LocalWire(root: Self.root, executable: service, paths: paths)
        let waiting = ["broker.next", "snapshot.wait", "thread.wait", "remote.wait"].contains(cmd)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: waiting ? .utility : .userInitiated).async {
                    do {
                        let socket = try wire.request(cmd, args, id: id)
                        if waiting {
                            wire.whenReadable(socket, continuation, indefinitely: cmd == "thread.wait")
                        } else {
                            continuation.resume(with: Result { try wire.finish(socket) })
                        }
                    } catch {
                        continuation.resume(throwing: error)
                    }
                }
            }
        } onCancel: {
            wire.cancel()
        }
    }

    private func startBroker() {
        guard broker == nil else { return }
        broker = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                do {
                    // The service waits for work or the next heartbeat. Re-arm immediately.
                    var args = self.visibilityHint
                    args["hold_ms"] = 3_600_000
                    let value = try await self.exchange("broker.next", args)
                    try Task.checkCancellation()
                    if let message = value as? [String: Any], !message.isEmpty {
                        self.receive(message)
                    }
                } catch {
                    guard !Task.isCancelled else { return }
                    self.releaseOwners()
                    try? await Task.sleep(for: .seconds(1))
                }
            }
        }
    }

    private func receive(_ message: [String: Any]) {
        if let owner = message["cancel"] as? String {
            release(owner)
            return
        }
        guard let id = message["id"] as? String, pending[id] == nil,
              let request = message["request"] as? [String: Any] else { return }
        // Showing a place takes no control, so it is never released or cancelled with an owner.
        let shows = request["surface"] as? String == "workspace"
        guard let owner = shows ? "" : request["owner"] as? String else { return }
        if !shows { owners.insert(owner) }
        // Keep polling for revocations during asynchronous navigation and file selection.
        let task = Task { [weak self] in
            guard let self, !Task.isCancelled else { return }
            let result = await HelixBrowserBroker.shared.execute(request)
            guard !Task.isCancelled else { return }
            defer { self.pending[id] = nil }
            do {
                _ = try await self.exchange("broker.reply", ["id": id, "result": result])
            } catch LinkError.invalid, LinkError.size, LinkError.disconnected {
                // A dropped reply can leave a live service waiting two minutes.
                // Report uncertainty once. The service accepts only the first
                // reply for this ID, and we never repeat the action.
                guard !Task.isCancelled else { return }
                _ = try? await self.exchange("broker.reply", ["id": id, "result": [
                    "ok": false, "outcome_unknown": true,
                    "error": "Helix could not return the result of this action. Check the page or app before retrying."
                ]])
            } catch {
                // There is no verified service waiting for this result.
            }
        }
        pending[id] = (owner, task)
    }

    private func release(_ owner: String) {
        for (id, work) in pending where work.owner == owner {
            work.task.cancel()
            pending[id] = nil
        }
        if owners.remove(owner) != nil { HelixBrowserBroker.shared.cancel(owner: owner) }
    }

    private func releaseOwners() {
        for owner in owners { release(owner) }
    }

    private func stopBroker() {
        broker?.cancel()
        broker = nil
        releaseOwners()
    }

    deinit {
        broker?.cancel()
        if case let .success(fd) = lease, fd >= 0 { close(fd) }
    }
}

private enum LinkError: LocalizedError {
    case stopped, absent, launch, peer, size, invalid, disconnected, service(String), anotherInterface, storage
    var errorDescription: String? {
        switch self {
        case .stopped: return "Helix Service is stopped. Start it to continue."
        case .storage: return "Helix needs a private, writable folder under Application Support owned by your account."
        case .anotherInterface: return "Another Helix window is already connected."
        case .absent: return "Helix Service did not start. Check the app installation and try again."
        case .launch: return "Couldn’t start Helix Service. Check the app installation."
        case .peer: return "Couldn’t verify Helix Service. Check for another copy of Helix running on this Mac."
        case .size: return "This request or response is too large."
        case .invalid: return "Helix couldn’t read the local service message."
        case .disconnected: return "Lost contact with Helix Service. Check the outcome before trying again."
        case let .service(message): return message
        }
    }
}

/// Only the local installation and data directories are stable across requests.
/// Always check the live peer credentials and executable on each socket.
private final class LocalPaths: @unchecked Sendable {
    private let lock = NSLock()
    private var known: [URL: String] = [:]

    // URL.resolvingSymlinksInPath() may return /tmp for /private/tmp. Use the same
    // kernel spelling as proc_pidpath and the service's canonical path hash.
    func canonicalPath(_ url: URL) -> String? {
        lock.lock()
        defer { lock.unlock() }
        if let path = known[url] { return path }
        var bytes = [CChar](repeating: 0, count: Int(PATH_MAX))
        guard realpath(url.path, &bytes) != nil else { return nil }
        let path = String(cString: bytes)
        known[url] = path
        return path
    }
}

/// Blocking socket I/O stays off the main actor. Only the worker closes the descriptor.
/// Cancellation interrupts an in-flight read without risking shutdown of a reused descriptor.
private final class LocalWire: @unchecked Sendable {
    let root: URL
    let executable: URL
    let paths: LocalPaths
    private let lock = NSLock()
    private var current: Int32 = -1
    private var waiting: DispatchSourceRead?
    private var cancelled = false

    init(root: URL, executable: URL, paths: LocalPaths) {
        self.paths = paths
        self.root = root
        self.executable = executable
    }

    func cancel() {
        lock.withLock {
            cancelled = true
            waiting?.cancel()
            if current >= 0 { _ = shutdown(current, SHUT_RDWR) }
        }
    }

    // Serialize the envelope as usual, then send the base64 bytes in place
    // of a unique marker. The service still reads one newline-delimited object.
    private static func frame(_ cmd: String, _ args: [String: Any], id: String) throws -> [Data] {
        var args = args
        var image: (marker: Data, bytes: Data)?
        if cmd == "broker.reply", var result = args["result"] as? [String: Any],
           let payload = result["image_base64"] as? HelixSnapshotPayload {
            let marker = UUID().uuidString
            image = (Data(marker.utf8), payload.base64)
            result["image_base64"] = marker
            args["result"] = result
        }
        let packet: [String: Any] = ["cmd": cmd, "args": args, "id": id]
        guard JSONSerialization.isValidJSONObject(packet) else { throw LinkError.invalid }
        var data = try JSONSerialization.data(withJSONObject: packet, options: [.withoutEscapingSlashes])
        data.append(10)
        let limit = 16 * 1024 * 1024
        guard let image else {
            guard data.count <= limit else { throw LinkError.size }
            return [data]
        }
        guard let slot = data.range(of: image.marker),
              slot == data.range(of: image.marker, options: .backwards) else { throw LinkError.invalid }
        guard data.count - slot.count + image.bytes.count <= limit else { throw LinkError.size }
        return [data[..<slot.lowerBound], image.bytes, data[slot.upperBound...]]
    }

    private func write(_ data: Data, to fd: Int32) throws {
        try data.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let n = Darwin.write(fd, bytes.baseAddress!.advanced(by: sent), bytes.count - sent)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw LinkError.disconnected }
                sent += n
            }
        }
    }

    private func release(_ fd: Int32) {
        lock.withLock {
            current = -1
            waiting = nil
        }
        close(fd)
    }

    /// Keep a long poll off worker threads until the first byte or EOF.
    /// The cancel handler runs once, after dispatch no longer watches the
    /// descriptor. Cancellation, timeout and incoming data can race.
    func whenReadable(_ fd: Int32, _ continuation: CheckedContinuation<Any, Error>, indefinitely: Bool) {
        let queue = DispatchQueue.global(qos: .utility)
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        let timeout = DispatchSource.makeTimerSource(queue: queue)
        timeout.schedule(deadline: indefinitely ? .distantFuture : .now() + 3_630)
        timeout.setEventHandler { [weak self] in self?.cancel() }
        source.setEventHandler { source.cancel() }
        source.setCancelHandler { [self] in
            timeout.cancel()
            continuation.resume(with: Result { try finish(fd) })
        }
        lock.withLock {
            waiting = source
            timeout.activate()
            source.activate()
            if cancelled { source.cancel() }
        }
    }

    func subscribe(thread: String?, output: AsyncThrowingStream<[HelixPush], Error>.Continuation) {
        let queue = DispatchQueue(label: "org.helix.snapshot", qos: .userInitiated)
        queue.async { [self] in
            do {
                let fd = try request("snapshot.subscribe", thread.map { ["thread": $0] } ?? [:],
                                     id: UUID().uuidString.lowercased())
                let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
                let reader = PushReader(queue: queue, output: output)
                source.setEventHandler {
                    do { try reader.read(fd) }
                    catch {
                        output.finish(throwing: error)
                        source.cancel()
                    }
                }
                source.setCancelHandler { [self] in
                    release(fd)
                    output.finish(throwing: LinkError.disconnected)
                }
                lock.withLock {
                    waiting = source
                    source.activate()
                    if cancelled { source.cancel() }
                }
            } catch { output.finish(throwing: error) }
        }
    }

    func request(_ cmd: String, _ args: [String: Any], id: String) throws -> Int32 {
        let parts = try Self.frame(cmd, args, id: id)
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw LinkError.disconnected }
        var sent = false
        defer { if !sent { release(fd) } }
        try lock.withLock {
            if cancelled { throw CancellationError() }
            current = fd
        }
        var one: Int32 = 1
        // A catalog refresh can include token renewal and retries. Give the connector
        // time to report its decision, especially for probes that use the plan.
        let seconds: Int = switch cmd {
        case "service.status": 2
        case "git.stage", "git.unstage", "git.commit", "git.push", "git.stage_hunk", "git.unstage_hunk",
             "git.stage_lines", "git.unstage_lines", "git.discard_hunk", "git.worktree_create", "git.worktree_remove": 600
        case "git.worktree_list", "git.worktree_status": 150
        case "git.pr", "git.pr_create", "git.pr_list", "git.pr_view": 150
        case "provider.login", "gmail.login", "mcp.login", "provider.probe": 600
        case "provider.models", "provider.limits", "provider.select", "provider.logout", "gmail.logout", "mcp.logout": 150
        default: 45
        }
        var timeout = timeval(tv_sec: seconds, tv_usec: 0)
        let length = socklen_t(MemoryLayout<timeval>.size)
        guard fcntl(fd, F_SETFD, FD_CLOEXEC) == 0,
              setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size)) == 0,
              setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, length) == 0,
              setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, length) == 0 else {
            throw LinkError.disconnected
        }
        try connectService(fd)
        try verify(fd)
        if lock.withLock({ cancelled }) { throw CancellationError() }
        for part in parts { try write(part, to: fd) }
        sent = true
        return fd
    }

    func finish(_ fd: Int32) throws -> Any {
        defer { release(fd) }
        if lock.withLock({ cancelled }) { throw LinkError.disconnected }
        let response = try readReply(fd)
        guard Self.decodable(response),
              let body = try? JSONSerialization.jsonObject(with: response) as? [String: Any],
              let ok = body["ok"] as? Bool else { throw LinkError.invalid }
        if !ok { throw LinkError.service(body["error"] as? String ?? "The service declined this request.") }
        guard let result = body["data"] else { throw LinkError.invalid }
        return result
    }

    private func connectService(_ fd: Int32) throws {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let path = socketPath()
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard path.utf8.count < capacity else { throw LinkError.invalid }
        withUnsafeMutableBytes(of: &address.sun_path) { dst in
            dst.copyBytes(from: path.utf8)
        }
        let size = socklen_t(address.sun_len)
        let code = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, size)
            }
        }
        if code < 0 {
            if errno == ENOENT || errno == ECONNREFUSED { throw LinkError.absent }
            throw LinkError.disconnected
        }
    }

    private func socketPath() -> String {
        let home = paths.canonicalPath(root) ?? root.path
        let path = home + "/control.sock"
        if path.utf8.count <= 103 { return path }
        let key = SHA256.hash(data: Data(home.utf8)).prefix(8).map { String(format: "%02x", $0) }.joined()
        return "/private/tmp/helix-\(getuid())-\(key)/control.sock"
    }

    private func verify(_ fd: Int32) throws {
        var uid = uid_t(), gid = gid_t()
        var token = audit_token_t()
        var length = socklen_t(MemoryLayout<audit_token_t>.size)
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        // It ended right after it took the connection, as in a restart. No command was written.
        guard getpeereid(fd, &uid, &gid) == 0,
              getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &length) == 0,
              length == MemoryLayout<audit_token_t>.size,
              proc_pidpath_audittoken(&token, &path, UInt32(path.count)) > 0 else { throw LinkError.absent }
        guard uid == geteuid(),
              let directory = paths.canonicalPath(executable.deletingLastPathComponent()),
              String(cString: path) == directory + "/helix-service" else {
            throw LinkError.peer
        }
    }

    /// JSONSerialization recurses per level and overflows this thread's stack
    /// before its own limit of 512. The service reads at most 128 levels.
    fileprivate static func decodable(_ data: Data) -> Bool {
        data.withUnsafeBytes { bytes in
            var depth = 0, quoted = false, escaped = false
            for byte in bytes {
                if escaped {
                    escaped = false
                } else if quoted {
                    if byte == UInt8(ascii: "\\") { escaped = true } else if byte == UInt8(ascii: "\"") { quoted = false }
                } else {
                    switch byte {
                    case UInt8(ascii: "\""): quoted = true
                    case UInt8(ascii: "["), UInt8(ascii: "{"):
                        depth += 1
                        if depth > 256 { return false }
                    case UInt8(ascii: "]"), UInt8(ascii: "}"): depth -= 1
                    default: break
                    }
                }
            }
            return true
        }
    }

    private func readReply(_ fd: Int32) throws -> Data {
        var result = Data()
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            let n = Darwin.read(fd, &chunk, chunk.count)
            if n < 0 && errno == EINTR { continue }
            guard n > 0 else { throw LinkError.disconnected }
            let end = chunk.withUnsafeBytes { bytes -> Int in
                guard let start = bytes.baseAddress, let separator = memchr(start, 10, n) else { return n }
                return start.distance(to: UnsafeRawPointer(separator))
            }
            guard result.count + end <= 64 * 1024 * 1024 else { throw LinkError.size }
            result.append(contentsOf: chunk.prefix(end))
            if end < n { return result }
        }
    }
}

/// Frames are ordered within one connection. Offsets count UTF-8 bytes, just
/// as in SQLite. An advancing cursor acknowledges a commit, never a preview.
enum HelixPush: Sendable {
    case ready(instance: Int64, cursor: Int64)
    case changed(Int64)
    case checkpoint(cursor: Int64, event: Int64, run: String, bytes: Int)
    case delta(event: Int64, run: String, offset: Int, text: String)
    case clock
}

/// Owned by the socket's serial queue. Neither a busy main actor nor a burst
/// of provider tokens may grow the queue without bound. On overflow the UI
/// takes a new snapshot instead of dropping individual appends.
private final class PushReader {
    let queue: DispatchQueue
    let output: AsyncThrowingStream<[HelixPush], Error>.Continuation
    private var line = Data()
    private var buffer = [UInt8](repeating: 0, count: 64 * 1024)
    private var cursor: Int64?
    private var batch: [HelixPush] = []
    private var nextFrame = DispatchTime.now()

    init(queue: DispatchQueue, output: AsyncThrowingStream<[HelixPush], Error>.Continuation) {
        self.queue = queue
        self.output = output
    }

    func read(_ fd: Int32) throws {
        let count = recv(fd, &buffer, buffer.count, MSG_DONTWAIT)
        if count < 0, errno == EAGAIN || errno == EINTR { return }
        guard count > 0 else { throw LinkError.disconnected }
        var start = 0
        for end in buffer[..<count].indices where buffer[end] == 10 {
            line.append(contentsOf: buffer[start..<end])
            guard line.count <= 64 * 1024 else { throw LinkError.size }
            let frame = try decode(line)
            line.removeAll(keepingCapacity: true)
            start = end + 1
            guard let frame else { continue }
            guard batch.count < 256 else { throw LinkError.size }
            if batch.isEmpty {
                // Coalesce a burst to one main-actor update per display frame.
                // No display link or timer runs when there are no messages.
                queue.asyncAfter(deadline: nextFrame) { [weak self] in self?.deliver() }
            }
            batch.append(frame)
        }
        line.append(contentsOf: buffer[start..<count])
        guard line.count <= 64 * 1024 else { throw LinkError.size }
    }

    private func deliver() {
        nextFrame = .now() + .milliseconds(16)
        if case .dropped = output.yield(batch) { output.finish(throwing: LinkError.disconnected) }
        batch.removeAll(keepingCapacity: true)
    }

    private func decode(_ line: Data) throws -> HelixPush? {
        guard LocalWire.decodable(line), let row = try JSONSerialization.jsonObject(with: line) as? [String: Any],
              let type = row["type"] as? String else { throw LinkError.invalid }
        guard let cursor else {
            guard type == "ready", let instance = row["instance"] as? Int64,
                  let at = row["cursor"] as? Int64, at >= instance else { throw LinkError.invalid }
            self.cursor = at
            return .ready(instance: instance, cursor: at)
        }
        if type == "clock" { return .clock }
        let event = row["event"] as? Int64
        if type == "delta" {
            guard let event, let run = row["run"] as? String, let text = row["text"] as? String,
                  let offset = row["offset"] as? Int, offset >= 0 else { throw LinkError.invalid }
            return .delta(event: event, run: run, offset: offset, text: text)
        }
        guard let next = row["cursor"] as? Int64, cursor < Int64.max, next == cursor + 1 else {
            throw LinkError.disconnected
        }
        self.cursor = next
        if type == "changed" { return .changed(next) }
        guard type == "checkpoint" else { throw LinkError.invalid }
        // A text commit in another chat advances the wire cursor above.
        // There is no open row to check, so leave the main actor asleep.
        if row["event"] == nil { return nil }
        guard let event, let run = row["run"] as? String, let bytes = row["bytes"] as? Int,
              bytes >= 0 else { throw LinkError.invalid }
        return .checkpoint(cursor: next, event: event, run: run, bytes: bytes)
    }
}
