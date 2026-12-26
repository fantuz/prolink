// SPDX-License-Identifier: GPL-3.0-only
import Foundation
import Darwin

enum Service {
    case monitor, share, virtual(count: Bool)

    var lineLimit: Int {
        switch self {
        case .monitor: return 128 * 1024
        case .share: return 4096
        case .virtual: return 512
        }
    }

    var stopTimeout: TimeInterval {
        if case .share = self { return 8 }
        return 3
    }
}

struct LiveState: Equatable {
    var decks: [Deck] = []
    var log: [String] = []
    var started = false
    var player: Int?
    var ejected = false
    var pendingMounts: Int?
    var categories: Int?
    var server: UInt8?

    mutating func consume(_ data: Data, for service: Service, diagnostic: Bool = false) throws {
        let line = String(decoding: data, as: UTF8.self)
        if case .share = service {
            log.append(labelText(line))
            if log.count > 80 { log.removeFirst() }
        }
        // Only complete stdout records can report readiness, release or a query result.
        guard !diagnostic else { return }
        switch service {
        case .monitor:
            decks = try Deck.snapshot(data)
            started = true
        case .share:
            if let number = (1...4).first(where: { line == "announcing as device \($0)" }) {
                player = number
            }
            if line == "press LINK on a CDJ; we should be listed as a source" { started = true }
            if line == "media ejected; stopped" { ejected = true }
            let prefix = "sharing stopped; waiting for deck eject timed out (pending mounts: "
            if line.hasPrefix(prefix), line.last == ")",
               let n = Int(line.dropFirst(prefix.count).dropLast()), (1...99999).contains(n),
               line == prefix + String(n) + ")" { pendingMounts = n }
        case .virtual(let count):
            struct Event: Report {
                let schema_version: Int
                let event: String
                let server: UInt8?
                let categories: Int?
            }
            let event = try Event.parse(data)
            let keys = try JSONSerialization.jsonObject(with: data) as? [String: Any]
            if !started && event.event == "started" && keys?.count == 2 {
                started = true
            } else if started && count && categories == nil && keys?.count == 4 &&
                        event.event == "linked", let id = event.server, id > 0,
                      let n = event.categories, (0...1_000_000).contains(n) {
                server = id
                categories = n
            } else {
                throw DesktopError("Unexpected Virtual CDJ event.")
            }
        }
    }

    func status(_ service: Service, finished: Bool = false) -> String {
        switch service {
        case .monitor:
            if finished { return "Listening stopped. Previous results cleared." }
            return decks.isEmpty ? "Listening only. Waiting for a deck…" : "Listening only · \(decks.count) online"
        case .share:
            if finished {
                if let mounts = pendingMounts {
                    return "Sharing stopped with \(mounts) mounts pending. Check the decks before unplugging."
                }
                return ejected ? "Media ejected. Sharing is off." :
                    "No clean eject confirmed. Check the decks before unplugging."
            }
            let identity = player.map { " as player \($0)" } ?? ""
            return started ? "Sharing\(identity) · Press LINK on a deck." : "Preparing to share\(identity)…"
        case .virtual(let count):
            let prefix = finished ? "Stopped" : "Player 2 active"
            if let server, let categories {
                return "\(prefix) · Server \(server) returned \(categories) top-level categories."
            }
            if !started && !finished { return "Starting Virtual CDJ…" }
            if !count { return "\(prefix) · No library requests." }
            return finished ? "Stopped without a category count." : "Player 2 active · Waiting for LINK in rekordbox…"
        }
    }
}

// One job per window. A single replaceable snapshot prevents fast publishers
// from queuing an unbounded number of view updates on the main thread.
final class Control: @unchecked Sendable {
    private let lock = NSLock()
    private var stopping = false
    private var latest: LiveState?

    func cancel() { lock.withLock { stopping = true } }
    var cancelled: Bool { lock.withLock { stopping } }
    func put(_ state: LiveState) { lock.withLock { latest = state } }
    func take() -> LiveState? {
        lock.withLock {
            defer { latest = nil }
            return latest
        }
    }
    func launch(_ process: Process) throws {
        try lock.withLock {
            try check(!stopping, "Cancelled before startup.")
            try process.run()
        }
    }
}

struct Runner {
    static let limit = 2 * 1024 * 1024
    let control: Control
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    struct Output {
        var data = Data()
        var live = LiveState()
    }

    // Read both pipes on the same background worker. Never call waitUntilExit
    // with a full pipe. EOF on the private input asks the CLI to eject cleanly.
    func run(_ executable: URL, _ arguments: [String], timeout: TimeInterval = 15,
             doctor: Bool = false, service: Service? = nil, adapter: Adapter? = nil) throws -> Output {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        let owner = service == nil ? nil : Pipe()
        if let owner { process.standardInput = owner } else { process.standardInput = FileHandle.nullDevice }
        let stdout = Pipe(), stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        try control.launch(process)
        var ended: TimeInterval?
        func stop() {
            guard ended == nil else { return }
            ended = now
            try? owner?.fileHandleForWriting.close()
        }
        defer {
            stop()
            if process.isRunning {
                _ = kill(process.processIdentifier, SIGKILL)
                process.waitUntilExit()
            }
        }

        var result = Output()
        var buffers = [Data(), Data()]
        var diagnostics = ""
        var deadline = now + timeout
        var recheck = now + 3
        var problem: Error?
        var pipes = [stdout, stderr].map {
            pollfd(fd: $0.fileHandleForReading.fileDescriptor, events: Int16(POLLIN), revents: 0)
        }
        var bytes = [UInt8](repeating: 0, count: 16384)
        while process.isRunning || pipes.contains(where: { $0.fd >= 0 }) {
            if control.cancelled { stop() }
            if ended == nil, now >= deadline {
                problem = DesktopError("The helper timed out. Refresh the source and try again.")
                stop()
            }
            if ended == nil, let adapter, now >= recheck {
                if !adapter.stillConnected() {
                    problem = DesktopError("The wired adapter changed. Check the decks and refresh adapters.")
                    stop()
                }
                recheck = now + 3
            }
            if let ended, now - ended >= (service?.stopTimeout ?? 0) {
                throw problem ?? DesktopError(service == nil ? "Cancelled." : "The helper did not stop cleanly. Check the decks.")
            }
            let ready = poll(&pipes, nfds_t(2), 100)
            if ready < 0 && errno == EINTR { continue }
            guard ready >= 0 else { throw DesktopError("Cannot read the helper output.") }
            for i in 0...1 where pipes[i].revents != 0 {
                let count = bytes.withUnsafeMutableBytes { Darwin.read(pipes[i].fd, $0.baseAddress, $0.count) }
                if count < 0 && errno == EINTR { continue }
                if count <= 0 {
                    pipes[i].fd = -1
                    if i == 0 && ended == nil && service != nil {
                        // Never leave a silent service alive after closing stdout.
                        deadline = min(deadline, now + 2)
                    }
                    if count < 0 || (i == 0 && service != nil && !buffers[i].isEmpty) {
                        problem = DesktopError("Incomplete helper response.")
                        stop()
                    }
                    continue
                }
                if problem != nil { continue }
                guard let service else {
                    try check(count <= Self.limit - buffers[i].count, "The helper output exceeded 2 MiB.")
                    buffers[i].append(contentsOf: bytes.prefix(count))
                    continue
                }
                do {
                    for byte in bytes.prefix(count) {
                        if byte != 10 {
                            try check(buffers[i].count < (i == 0 ? service.lineLimit : 4096) - 1,
                                      "The helper sent an oversized record.")
                            buffers[i].append(byte)
                            continue
                        }
                        if buffers[i].last == 13 { buffers[i].removeLast() }
                        if i == 1 { diagnostics = labelText(String(decoding: buffers[i], as: UTF8.self)) }
                        try result.live.consume(buffers[i], for: service, diagnostic: i == 1)
                        buffers[i].removeAll(keepingCapacity: true)
                        if i == 0 {
                            if case .monitor = service { deadline = now + 8 }
                            if case .share = service, result.live.started { deadline = .infinity }
                        }
                    }
                    control.put(result.live)
                } catch {
                    problem = error
                    stop()
                }
            }
        }
        process.waitUntilExit()
        if let problem { throw problem }
        if service == nil {
            try check(!control.cancelled, "Cancelled.")
            result.data = buffers[0]
            diagnostics = String(decoding: buffers[1], as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let reported = doctor && process.terminationStatus == 1 &&
            diagnostics.split(separator: "\n").contains("error: USB export check did not pass; see the report")
        if process.terminationStatus != 0 && !reported {
            throw DesktopError(diagnostics.isEmpty ? "The helper stopped unexpectedly." : labelText(diagnostics))
        }
        if let service, !control.cancelled {
            if case .monitor = service { throw DesktopError("Listening ended. Refresh adapters and check the cable.") }
            if case .virtual = service { try check(result.live.started, "Virtual CDJ never started.") }
        }
        return result
    }
}

extension Adapter {
    // Check the exact address AND mask again during service without launching
    // another process, probing a device or selecting a different route.
    func stillConnected() -> Bool {
        guard if_nametoindex(name) == index else { return false }
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0, let first else { return false }
        defer { freeifaddrs(first) }
        var matches = 0
        var next: UnsafeMutablePointer<ifaddrs>? = first
        while let item = next {
            let row = item.pointee
            next = row.ifa_next
            guard let addr = row.ifa_addr, Int32(addr.pointee.sa_family) == AF_INET,
                  String(cString: row.ifa_name) == name else { continue }
            guard let mask = row.ifa_netmask, row.ifa_flags & UInt32(IFF_RUNNING) != 0,
                  row.ifa_flags & UInt32(IFF_UP) != 0 else { return false }
            func ipv4(_ p: UnsafeMutablePointer<sockaddr>) -> in_addr_t {
                p.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee.sin_addr.s_addr }
            }
            if ipv4(addr) != inet_addr(address) || ipv4(mask) != inet_addr(netmask) { return false }
            matches += 1
        }
        return matches == 1
    }
}
