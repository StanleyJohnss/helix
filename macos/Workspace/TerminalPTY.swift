import Darwin
import Foundation

/// The PTY lives exactly as long as its workspace tab. Sources and writes run
/// serially on the main queue and never wait on a blocked foreground command.
final class HelixTerminalPTY {
    let pid: pid_t
    private let master: Int32
    private let reader: DispatchSourceRead
    private let child: DispatchSourceProcess
    private var input = Data()
    private var closed = false
    var output: (Data) -> Void = { _ in }
    var ended: (Int32) -> Void = { _ in }

    init(shell: String, directory: String, environment: [String: String], rows: Int, columns: Int) throws {
        var size = Self.size(rows, columns)
        var fd: Int32 = -1
        let process = try Self.launch(shell, directory, environment, &fd, &size)
        guard fcntl(fd, F_SETFL, O_NONBLOCK) != -1, fcntl(fd, F_SETFD, FD_CLOEXEC) != -1 else {
            let error = POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            Darwin.close(fd)
            kill(process, SIGKILL)
            Self.reap(process)
            throw error
        }
        pid = process
        master = fd
        reader = DispatchSource.makeReadSource(fileDescriptor: fd, queue: .main)
        child = DispatchSource.makeProcessSource(identifier: process, eventMask: .exit, queue: .main)
        reader.setEventHandler { [weak self] in _ = self?.read() }
        reader.setCancelHandler { [fd] in Darwin.close(fd) }
        child.setEventHandler { [weak self] in self?.finished() }
        reader.activate()
        child.activate()
    }

    deinit { close() }

    private static func launch(_ shell: String, _ directory: String, _ environment: [String: String],
                               _ fd: inout Int32, _ size: inout winsize) throws -> pid_t {
        func check(_ result: Int32) throws {
            guard result == 0 else { throw POSIXError(POSIXErrorCode(rawValue: result) ?? .EIO) }
        }
        var actions: posix_spawn_file_actions_t?
        var attrs: posix_spawnattr_t?
        try check(posix_spawn_file_actions_init(&actions))
        defer { posix_spawn_file_actions_destroy(&actions) }
        try check(posix_spawnattr_init(&attrs))
        defer { posix_spawnattr_destroy(&attrs) }
        // An interactive shell needs normal job control and no inherited app descriptors.
        for stream in [STDIN_FILENO, STDOUT_FILENO, STDERR_FILENO] {
            try check(posix_spawn_file_actions_addinherit_np(&actions, stream))
        }
        var empty = sigset_t(0), defaults = sigset_t.max
        try check(posix_spawnattr_setsigmask(&attrs, &empty))
        try check(posix_spawnattr_setsigdefault(&attrs, &defaults))
        let flags = POSIX_SPAWN_SETEXEC | POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK
        try check(posix_spawnattr_setflags(&attrs, Int16(flags)))

        var values = environment
        values["HELIX_UPDATE_PENDING"] = nil
        values["PWD"] = directory
        values["TERM"] = "xterm-256color"
        values["COLORTERM"] = "truecolor"
        values["TERM_PROGRAM"] = "Helix"
        let name = "-" + (shell as NSString).lastPathComponent
        var argv = [strdup(name), strdup("-i"), nil]
        var envp = values.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer {
            argv.forEach { free($0) }
            envp.forEach { free($0) }
        }
        guard !argv.dropLast().contains(nil), !envp.dropLast().contains(nil) else { throw POSIXError(.ENOMEM) }
        // forkpty creates a controlling terminal. Prepare all pointers before
        // the fork. In the child only change directory and replace the image.
        let process = shell.withCString { executable in
            directory.withCString { path in
                argv.withUnsafeMutableBufferPointer { args in
                    envp.withUnsafeMutableBufferPointer { env in
                        let arguments = args.baseAddress!, variables = env.baseAddress!
                        let child = forkpty(&fd, nil, nil, &size)
                        if child == 0 {
                            if chdir(path) == 0 {
                                posix_spawn(nil, executable, &actions, &attrs, arguments, variables)
                            }
                            _exit(127)
                        }
                        return child
                    }
                }
            }
        }
        guard process > 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
        return process
    }

    private static func size(_ rows: Int, _ columns: Int) -> winsize {
        winsize(ws_row: UInt16(clamping: rows), ws_col: UInt16(clamping: columns), ws_xpixel: 0, ws_ypixel: 0)
    }

    func resize(rows: Int, columns: Int) {
        guard !closed, !reader.isCancelled else { return }
        var size = Self.size(rows, columns)
        _ = ioctl(master, TIOCSWINSZ, &size)
    }

    private func read() -> Int {
        guard !closed, !reader.isCancelled else { return 0 }
        var bytes = [UInt8](repeating: 0, count: 16_384)
        let count = Darwin.read(master, &bytes, bytes.count)
        if count > 0 { output(Data(bytes.prefix(count))); return count }
        if count == 0 || (errno != EAGAIN && errno != EINTR) { reader.cancel() }
        return 0
    }

    func send(_ text: String) {
        guard !closed, !reader.isCancelled else { return }
        let idle = input.isEmpty
        input.append(contentsOf: text.utf8)
        if idle { flush() }
    }

    private func flush() {
        guard !closed, !reader.isCancelled, !input.isEmpty else { return }
        let count = input.withUnsafeBytes { Darwin.write(master, $0.baseAddress!, $0.count) }
        if count > 0 { input.removeFirst(count) }
        else if errno != EAGAIN && errno != EINTR { input.removeAll() }
        // Only back off while the PTY has a partial paste still to accept.
        if !input.isEmpty {
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(8)) { [weak self] in self?.flush() }
        }
    }

    private func finished() {
        guard !closed else { return }
        // Drain what was produced before exit. A detached writer must not
        // keep this loop (and the main thread) alive indefinitely.
        if !reader.isCancelled {
            var waiting: Int32 = 0
            // Darwin's FIONREAD = _IOR('f', 127, int) is not imported by Swift.
            let available = UInt(IOC_OUT) | UInt(MemoryLayout<Int32>.size << 16) | (UInt(UInt8(ascii: "f")) << 8) | 127
            _ = ioctl(master, available, &waiting)
            repeat {
                let count = read()
                if count == 0 { break }
                waiting -= Int32(count)
            } while waiting > 0
        }
        closed = true
        child.cancel()
        reader.cancel()
        ended(Self.reap(pid))
    }

    @discardableResult
    private static func reap(_ pid: pid_t) -> Int32 {
        var status: Int32 = 0
        while waitpid(pid, &status, 0) < 0 && errno == EINTR {}
        return status
    }

    /// A job-control shell gives background commands their own process groups.
    /// Look up only processes on this PTY and verify they belong to its session.
    private func jobs() -> [pid_t] {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return [] }
        let tty = UInt32(PROC_TTY_ONLY)
        let bytes = proc_listpids(tty, info.e_tdev, nil, 0)
        guard bytes > 0 else { return [] }
        let stride = MemoryLayout<pid_t>.stride
        var ids = [pid_t](repeating: 0, count: Int(bytes) / stride)
        let n = proc_listpids(tty, info.e_tdev, &ids, bytes)
        guard n > 0 else { return [] }
        return ids.prefix(Int(n) / stride).filter { $0 > 1 && $0 != pid && getsid($0) == pid }
    }

    private static let reaping = DispatchGroup()

    /// Includes tabs closed just before the app received Quit.
    static func finishClosing() { reaping.wait() }

    func close() {
        guard !closed else { return }
        closed = true
        child.cancel()
        let foreground = reader.isCancelled ? -1 : tcgetpgrp(master)
        let members = jobs()
        reader.cancel()
        // Let the shell and jobs flush and exit. Keep the leader unreaped until
        // cleanup so a new terminal cannot be assigned the same session ID.
        if foreground > 1 && foreground != pid { kill(-foreground, SIGHUP) }
        for job in members where getpgid(job) != foreground && getsid(job) == pid { kill(job, SIGHUP) }
        kill(pid, SIGHUP)
        let finish: @Sendable () -> Void = { [pid] in
            for _ in 0..<20 {
                if !members.contains(where: { getsid($0) == pid }) {
                    let result = waitpid(pid, nil, WNOHANG)
                    if result == pid || (result < 0 && errno == ECHILD) { return }
                }
                usleep(10_000)
            }
            for job in members where getsid(job) == pid { kill(job, SIGKILL) }
            kill(pid, SIGKILL)
            Self.reap(pid)
        }
        DispatchQueue.global(qos: .utility).async(group: Self.reaping, execute: finish)
    }
}
