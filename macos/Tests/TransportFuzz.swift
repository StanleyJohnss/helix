import Darwin
import Foundation

// Seeded fuzzing of how the interface reads the service: replies and browser
// requests. Built and run by `fuzz-transport.sh`, which names this program
// helix-service so that the peer check accepts its own fake service.

/// The two types Transport takes from the browser.
struct HelixSnapshotPayload { let base64: Data }

@MainActor final class HelixBrowserBroker {
    static let shared = HelixBrowserBroker()
    private(set) var owner: String?
    var executed = 0

    func execute(_ request: [String: Any]) async -> [String: Any] {
        owner = request["owner"] as? String
        if owner == "lost-reply" { return ["ok": true] }
        executed += 1
        switch executed % 4 {
        case 0: return ["image_base64": HelixSnapshotPayload(base64: Data("\"aGVsaXg=\"".utf8.dropFirst().dropLast()))]
        case 1: return ["ok": Double.nan]
        case 2: return ["text": String(repeating: "x", count: 17 * 1024 * 1024)]
        default: return ["echo": request]
        }
    }

    func cancel(owner: String) { if self.owner == owner { self.owner = nil } }
}

private struct Rng {
    var state: UInt64

    mutating func below(_ n: Int) -> Int {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return Int((z ^ (z >> 31)) % UInt64(max(n, 1)))
    }

    mutating func pick(_ list: [String]) -> String { list[below(list.count)] }
}

private func value(_ rng: inout Rng, _ depth: Int) -> String {
    switch rng.below(10) {
    case 0: return "null"
    case 1: return rng.pick(["true", "false", "0", "-1", "1e999", "18446744073709551616", "-0.0", "1.5e308"])
    case 2 where depth < 3: return "[" + (0..<rng.below(4)).map { _ in value(&rng, depth + 1) }.joined(separator: ",") + "]"
    case 3 where depth < 3, 4 where depth < 3:
        let keys = ["id", "request", "owner", "surface", "cancel", "running", "ok", "data", "error"]
        return "{" + (0..<rng.below(5)).map { _ in "\"\(rng.pick(keys))\":" + value(&rng, depth + 1) }.joined(separator: ",") + "}"
    case 5:
        let open = rng.pick(["[", "{\"a\":"]), count = rng.pick(["10", "600", "100000"])
        return String(repeating: open, count: Int(count)!)
    default: return "\"" + rng.pick(["", "a", "workspace", "\\u0000", "\\ud800", "é👨‍👩‍👧", "o1", "o2", "x\\n"]) + "\""
    }
}

/// A browser request or cancellation, mostly well formed so that it is carried
/// out. A reply the interface refuses pauses its polling for a second.
private func browser(_ rng: inout Rng) -> Data {
    func name(_ rng: inout Rng) -> String {
        rng.below(6) == 0 ? value(&rng, 2) : "\"" + rng.pick(["o1", "o2", "workspace", ""]) + "\""
    }
    let data: String
    switch rng.below(8) {
    case 0: data = "{\"cancel\":" + name(&rng) + "}"
    case 1: data = "{}"
    case 2: data = rng.below(8) == 0 ? value(&rng, 0) : "{\"id\":" + name(&rng) + ",\"request\":" + value(&rng, 2) + "}"
    default:
        data = "{\"id\":\"c\(rng.below(5))\",\"request\":{\"owner\":" + name(&rng) + ",\"surface\":" + name(&rng) + "}}"
    }
    return Data("{\"ok\":true,\"data\":\(data)}\n".utf8)
}

/// One reply, possibly damaged: what follows the first newline is ignored.
private func reply(_ rng: inout Rng) -> Data {
    var text = "{\"ok\":" + rng.pick(["true", "true", "true", "false", "1", "\"yes\"", "null"])
        + ",\"data\":" + value(&rng, 0) + ",\"error\":" + value(&rng, 2) + "}"
    if rng.below(10) == 0 { text = value(&rng, 0) }
    var bytes = Array(text.utf8)
    for _ in 0..<(rng.below(3) == 0 ? rng.below(4) : 0) {
        let at = rng.below(bytes.count + 1)
        switch rng.below(5) {
        case 0: bytes.removeSubrange(at...)
        case 1: bytes.insert(UInt8(rng.below(256)), at: at)
        case 2: bytes.insert(10, at: at)
        case 3: bytes.insert(contentsOf: [0xFF, 0xFE, 0, 0], at: 0)
        default: if at < bytes.count { bytes[at] ^= 1 << rng.below(8) }
        }
    }
    if rng.below(2000) == 0 { bytes = Array(repeating: 32, count: 1 << 20) + bytes }
    if rng.below(8) != 0 { bytes.append(10) }
    return Data(bytes)
}

/// A service that answers every request from the seed. Runs on its own threads.
private final class FakeService: @unchecked Sendable {
    private let lock = NSLock()
    private var rng = Rng(state: 0)
    private var broker = Rng(state: 0)
    private let listener: Int32
    private var sentClick = false
    private var receivedUnknown = false

    var reportedUnknown: Bool { lock.withLock { receivedUnknown } }

    func seed(_ seed: UInt64) {
        lock.withLock {
            rng = Rng(state: seed)
            broker = Rng(state: ~seed)
        }
    }

    init(path: String) {
        listener = socket(AF_UNIX, SOCK_STREAM, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        precondition(path.utf8.count < MemoryLayout.size(ofValue: address.sun_path), "socket path too long")
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8) }
        let size = socklen_t(address.sun_len)
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(listener, $0, size) }
        }
        precondition(bound == 0 && listen(listener, 64) == 0, "cannot listen")
        Thread.detachNewThread { [self] in
            while true {
                let fd = accept(listener, nil, nil)
                if fd < 0 { continue }
                Thread.detachNewThread { [self] in serve(fd) }
            }
        }
    }

    private func serve(_ fd: Int32) {
        defer { close(fd) }
        var one: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        var request = Data()
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        while !request.contains(10) {
            let n = read(fd, &chunk, chunk.count)
            guard n > 0 else { return }
            request.append(contentsOf: chunk.prefix(n))
        }
        if request.range(of: Data("\"regression.valid\"".utf8)) != nil {
            let bytes = Array("{\"ok\":true,\"data\":{}}\n".utf8)
            _ = write(fd, bytes, bytes.count)
            return
        }
        if request.range(of: Data("\"snapshot.subscribe\"".utf8)) != nil {
            let gap = request.range(of: Data("\"gap\"".utf8)) != nil
            let frames = [
                #"{"type":"ready","instance":10,"cursor":11}"#,
                #"{"type":"delta","run":"r","event":5,"offset":1,"text":"🌏"}"#,
                #"{"type":"delta","run":"r","event":5,"offset":5,"text":"!"}"#,
                #"{"type":"checkpoint","cursor":12,"run":"r","event":5,"bytes":6}"#,
                #"{"type":"checkpoint","cursor":13}"#,
                gap ? #"{"type":"changed","cursor":15}"# : #"{"type":"changed","cursor":14}"#
            ]
            // Split even the UTF-8 scalar. The client cancels on success or
            // rejects the skipped cursor before the server closes the socket.
            for var byte in (frames.joined(separator: "\n") + "\n").utf8 {
                guard write(fd, &byte, 1) == 1 else { return }
            }
            var ready = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
            _ = poll(&ready, 1, 5_000)
            return
        }
        if request.range(of: Data("\"regression.deep\"".utf8)) != nil {
            let deep = String(repeating: "{\"a\":", count: 500) + "1" + String(repeating: "}", count: 500)
            let bytes = Array("{\"ok\":true,\"data\":\(deep)}\n".utf8)
            _ = write(fd, bytes, bytes.count)
            return
        }
        let polling = request.range(of: Data("\"broker.next\"".utf8)) != nil
        // A dropped reply does not imply that the service quit. Accept the
        // small uncertainty report for the same action on a fresh connection.
        if request.range(of: Data("\"lost-reply\"".utf8)) != nil {
            if request.range(of: Data("\"outcome_unknown\":true".utf8)) != nil {
                lock.withLock { receivedUnknown = true }
                let bytes = Array("{\"ok\":true,\"data\":{}}\n".utf8)
                _ = write(fd, bytes, bytes.count)
            }
            return
        }
        // The interface asks again at once, so pace it.
        if polling { usleep(2000) }
        var cut = 0
        let data = lock.withLock {
            if polling && !sentClick {
                sentClick = true
                return Data((#"{"ok":true,"data":{"id":"lost-reply","request":{"owner":"lost-reply","surface":"browser","action":"click"}}}"# + "\n").utf8)
            }
            if polling {
                // Keep malformed random polls from cancelling the regression.
                return receivedUnknown ? browser(&broker) : Data("{\"ok\":true,\"data\":{}}\n".utf8)
            }
            let data = reply(&rng)
            cut = rng.below(3) == 0 ? 1 + rng.below(64) : data.count
            return data
        }
        if cut == 0 { cut = data.count }
        data.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let n = write(fd, bytes.baseAddress!.advanced(by: sent), min(cut, bytes.count - sent))
                guard n > 0 else { return }
                sent += n
            }
        }
    }
}

@main @MainActor private struct TransportFuzz {
    private enum Finished: Error { case received }

    private static func stream(_ transport: Transport) async {
        let row: HelixObject = ["id": 5, "run": "r", "kind": "assistant", "text": "A", "data": ["streaming": true]]
        // Subscribe midway through a burst. The checkpoint repairs the
        // missing globe, but the trailing exclamation is still only in memory.
        let mixed: [HelixPush] = [.checkpoint(cursor: 12, event: 5, run: "r", bytes: 5),
                                  .delta(event: 5, run: "r", offset: 5, text: "!")]
        var committed = row, reads = 0
        let recovered = await HelixStream.preview(mixed) {
            ([committed], Int64(11 + reads))
        } resync: {
            committed["text"] = "A🌏"
            reads += 1
        }
        guard reads == 1, recovered?.events[0].string("text") == "A🌏!" else {
            print("transport: a checkpoint swallowed a later fragment from the same frame")
            exit(3)
        }
        for gap in [true, false] {
            var frames: [HelixPush] = []
            do {
                try await transport.subscribe(thread: gap ? "gap" : "fresh") { batch in
                    frames += batch
                    if batch.contains(where: { if case .changed = $0 { true } else { false } }) {
                        throw Finished.received
                    }
                }
            } catch Finished.received {
                precondition(!gap)
                guard frames.count == 5, case .checkpoint(12, 5, "r", 6) = frames[3], case .changed(14) = frames.last else {
                    print("transport: a checkpoint from another chat woke the window or broke its cursor")
                    exit(3)
                }
                let edits = HelixStream.Edits(frames, events: [row], cursor: 11)
                precondition(!edits.missing && edits.revised.count == 1)
                let preview = edits.events[0]
                precondition(preview.string("text") == "A🌏!")
                let repeated = HelixStream.Edits(frames, events: [preview], cursor: 12)
                precondition(repeated.revised.isEmpty)
                precondition(HelixStream.Edits(Array(frames.dropFirst(2)), events: [row], cursor: 11).missing)
                precondition(HelixStream.reconcile(row, with: preview).string("text") == "A🌏!")
                var done = row
                done["data"] = [:] as HelixObject
                precondition(HelixStream.reconcile(done, with: preview).string("text") == "A")
            } catch {
                precondition(gap && Transport.lostContact(error))
            }
        }
    }

    static func main() async {
        let environment = ProcessInfo.processInfo.environment
        let start = environment["HELIX_FUZZ_START"].flatMap(UInt64.init) ?? 0
        let count = environment["HELIX_FUZZ_SEEDS"].flatMap(UInt64.init) ?? 3000
        var resolved = [CChar](repeating: 0, count: Int(PATH_MAX))
        guard let home = environment["HELIX_HOME"], realpath(home, &resolved) != nil else { fatalError("set HELIX_HOME") }
        let service = FakeService(path: String(cString: resolved) + "/control.sock")
        let transport = Transport()
        await stream(transport)
        var read = 0, refused: [String: Int] = [:]
        // Without this a harness that cannot reach its service would pass.
        do { _ = try await transport.send("regression.valid") } catch {
            print("transport: a valid reply was refused: \(error.localizedDescription)")
            exit(3)
        }
        // Found by this fuzzer: deep nesting overflowed the decoding thread's stack.
        do {
            _ = try await transport.send("regression.deep")
            print("transport: a reply nested 500 deep was accepted")
            exit(3)
        } catch {
            guard error.localizedDescription == "Helix couldn’t read the local service message." else {
                print("transport: a reply nested 500 deep failed differently: \(error.localizedDescription)")
                exit(3)
            }
        }
        let began = Date()
        for seed in start..<(start + count) {
            service.seed(seed)
            var seedLine = Array("\(seed)\n".utf8)
            _ = pwrite(STDERR_FILENO, &seedLine, seedLine.count, 0)
            let asked = Date()
            do {
                _ = try await transport.send(seed % 3 == 0 ? "provider.models" : "snapshot", ["thread": "t"])
                read += 1
            } catch {
                refused[String(error.localizedDescription.prefix(40)), default: 0] += 1
            }
            if Date().timeIntervalSince(asked) > 10 { print("transport: slow reply at seed \(seed)"); exit(3) }
        }
        // Browser requests arrive beside the commands. Let the last ones run.
        try? await Task.sleep(for: .seconds(2))
        print("transport: \(count) seeds from \(start) in \(Int(Date().timeIntervalSince(began))) s, \(read) read, "
              + "\(refused.values.reduce(0, +)) refused \(refused), \(HelixBrowserBroker.shared.executed) browser requests")
        transport.suspend()
        if !service.reportedUnknown { print("transport: the lost click reply left the service waiting"); exit(3) }
        if count >= 100, read == 0 || HelixBrowserBroker.shared.executed == 0 {
            print("transport: nothing was decoded")
            exit(3)
        }
    }
}
