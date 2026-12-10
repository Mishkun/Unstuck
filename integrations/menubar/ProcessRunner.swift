import Foundation
import Darwin

private func childEnvironment() -> [String: String] {
    let env = ProcessInfo.processInfo.environment
    var result = [
        "HOME": NSHomeDirectory(), "USER": NSUserName(),
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
        "TMPDIR": env["TMPDIR"] ?? NSTemporaryDirectory(), "LANG": "en_US.UTF-8"
    ]
    if let xdg = env["XDG_CONFIG_HOME"] { result["XDG_CONFIG_HOME"] = xdg }
    return result
}

// All calls run on the app's single serial worker. Output is never logged.
func run(_ executable: String, _ arguments: [String], cwd: String, timeout: TimeInterval = 5) throws -> Data {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = arguments
    process.currentDirectoryURL = URL(fileURLWithPath: cwd)
    process.environment = childEnvironment()
    let pipe = Pipe()
    process.standardOutput = pipe
    process.standardError = FileHandle.nullDevice
    try process.run()
    // Drain concurrently so a full pipe cannot deadlock the timeout.
    final class Output: @unchecked Sendable { var data = Data() }
    let output = Output()
    let drained = DispatchSemaphore(value: 0)
    DispatchQueue.global().async {
        while let chunk = try? pipe.fileHandleForReading.read(upToCount: 65536), !chunk.isEmpty {
            if output.data.count < 2_000_000 { output.data.append(chunk) }
        }
        drained.signal()
    }
    let deadline = Date().addingTimeInterval(timeout)
    while process.isRunning && Date() < deadline { Thread.sleep(forTimeInterval: 0.02) }
    let timedOut = process.isRunning
    if timedOut {
        process.terminate()
        let grace = Date().addingTimeInterval(0.25)
        while process.isRunning && Date() < grace { Thread.sleep(forTimeInterval: 0.01) }
        if process.isRunning { kill(process.processIdentifier, SIGKILL) }
    }
    process.waitUntilExit()
    guard drained.wait(timeout: .now() + 1) == .success,
          !timedOut, process.terminationStatus == 0, output.data.count < 2_000_000 else {
        throw InboxError.unavailable
    }
    return output.data
}

// Confined to the app's counts queue. posix_spawn creates a private process group
// atomically, so a hung worker AND its SSH descendants can be terminated safely.
// No control socket, detached process, or additional LaunchAgent.
final class CountsWorker {
    private let executable: String
    private let arguments: [String]
    private let cwd: String
    private let environment: [String: String]
    private(set) var processID: pid_t?
    private var input: Pipe?
    private var output: Pipe?

    init(_ executable: String, _ arguments: [String], cwd: String, environment: [String: String] = [:]) {
        self.executable = executable
        self.arguments = arguments
        self.cwd = cwd
        self.environment = environment
        // A dead worker must turn a write into EPIPE, not terminate the tray.
        signal(SIGPIPE, SIG_IGN)
    }

    private func start() throws {
        guard processID == nil else { return }
        let incoming = Pipe(), outgoing = Pipe()
        var actions: posix_spawn_file_actions_t?
        var attributes: posix_spawnattr_t?
        guard posix_spawn_file_actions_init(&actions) == 0 else { throw InboxError.unavailable }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { throw InboxError.unavailable }
        defer { posix_spawnattr_destroy(&attributes) }
        guard posix_spawn_file_actions_adddup2(&actions, incoming.fileHandleForReading.fileDescriptor, STDIN_FILENO) == 0,
              posix_spawn_file_actions_adddup2(&actions, outgoing.fileHandleForWriting.fileDescriptor, STDOUT_FILENO) == 0,
              posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0,
              posix_spawn_file_actions_addchdir_np(&actions, cwd) == 0,
              posix_spawnattr_setpgroup(&attributes, 0) == 0,
              posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT)) == 0 else {
            throw InboxError.unavailable
        }
        let argv = ([executable] + arguments).map { strdup($0) } + [nil]
        let environment = childEnvironment().merging(environment) { _, override in override }
            .map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer { for pointer in argv + environment { free(pointer) } }
        var pid: pid_t = 0
        let result = argv.withUnsafeBufferPointer { args in
            environment.withUnsafeBufferPointer { env in
                posix_spawn(&pid, executable, &actions, &attributes,
                            UnsafeMutablePointer(mutating: args.baseAddress!),
                            UnsafeMutablePointer(mutating: env.baseAddress!))
            }
        }
        guard result == 0 else { throw InboxError.unavailable }
        processID = pid
        input = incoming; output = outgoing
        incoming.fileHandleForReading.closeFile()
        outgoing.fileHandleForWriting.closeFile()
        let descriptor = outgoing.fileHandleForReading.fileDescriptor
        _ = fcntl(descriptor, F_SETFL, fcntl(descriptor, F_GETFL) | O_NONBLOCK)
    }

    func poll(timeout: TimeInterval = 16) throws -> Counts {
        do {
            let deadline = Date().addingTimeInterval(timeout)
            try start()
            guard let input, let output else { throw InboxError.unavailable }
            let request: [UInt8] = [10]
            guard Darwin.write(input.fileHandleForWriting.fileDescriptor, request, 1) == 1 else {
                throw InboxError.unavailable
            }
            let descriptor = output.fileHandleForReading.fileDescriptor
            var data = Data()
            while Date() < deadline {
                var event = pollfd(fd: descriptor, events: Int16(POLLIN | POLLHUP), revents: 0)
                let milliseconds = Int32(max(1, min(100, deadline.timeIntervalSinceNow * 1000)))
                let ready = Darwin.poll(&event, 1, milliseconds)
                if ready < 0 && errno == EINTR { continue }
                guard ready >= 0 else { throw InboxError.unavailable }
                if ready == 0 { continue }
                var bytes = [UInt8](repeating: 0, count: 4096)
                let size = Darwin.read(descriptor, &bytes, bytes.count)
                if size < 0 && (errno == EAGAIN || errno == EINTR) { continue }
                guard size > 0 else { throw InboxError.unavailable }
                data.append(contentsOf: bytes.prefix(size))
                guard data.count <= 4096 else { throw InboxError.unavailable }
                if let newline = data.firstIndex(of: 10) {
                    // Reject extra or unsolicited responses; one poll owns one line.
                    guard newline == data.index(before: data.endIndex) else { throw InboxError.unavailable }
                    return try WorkerCounts.parse(Data(data[..<newline]))
                }
            }
            throw InboxError.unavailable
        } catch {
            close()
            throw InboxError.unavailable
        }
    }

    func close() {
        guard let pid = processID else { return }
        processID = nil
        // EOF asks Bun to unsubscribe and close SSH before any escalation.
        try? input?.fileHandleForWriting.close()
        input = nil
        var status: Int32 = 0
        func reap(until deadline: Date) -> Bool {
            repeat {
                let result = waitpid(pid, &status, WNOHANG)
                if result == pid || (result < 0 && errno == ECHILD) { return true }
                Thread.sleep(forTimeInterval: 0.01)
            } while Date() < deadline
            return false
        }
        var reaped = reap(until: Date().addingTimeInterval(0.7))
        // Even when the worker exited first, reap its remaining SSH process group.
        kill(-pid, SIGTERM)
        if !reaped { reaped = reap(until: Date().addingTimeInterval(0.2)) }
        kill(-pid, SIGKILL)
        if !reaped { _ = reap(until: Date().addingTimeInterval(0.2)) }
        try? output?.fileHandleForReading.close()
        output = nil
    }
}
