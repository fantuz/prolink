// SPDX-License-Identifier: GPL-3.0-only
// Observe the real no-arguments launch externally. No screenshots, UI scripting,
// Accessibility permission, window titles, or access to signing credentials.
import AppKit
import CoreGraphics
import Darwin

private struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

@main @MainActor
enum LaunchCheck {
    static var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    static func visible(_ app: NSRunningApplication) -> Bool {
        guard app.isFinishedLaunching, !app.isHidden, app.activationPolicy == .regular else { return false }
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                                 kCGNullWindowID) as? [[String: Any]] ?? []
        return windows.contains { window in
            guard window[kCGWindowOwnerPID as String] as? Int32 == app.processIdentifier,
                  window[kCGWindowLayer as String] as? Int == 0,
                  let bounds = window[kCGWindowBounds as String] as? [String: Double] else { return false }
            return (bounds["Width"] ?? 0) >= 700 && (bounds["Height"] ?? 0) >= 450
        }
    }

    // Cumulative process time, not ps's decayed %cpu including cold start.
    static func cpuSeconds(_ pid: pid_t) throws -> Double {
        let task = Process(), output = Pipe()
        task.executableURL = URL(fileURLWithPath: "/bin/ps")
        task.arguments = ["-p", String(pid), "-o", "time="]
        task.standardOutput = output
        try task.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        task.waitUntilExit()
        let fields = String(decoding: data, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines).split(separator: ":")
        guard task.terminationStatus == 0, (2...3).contains(fields.count) else {
            throw Failure("Cannot measure the new application's CPU time.")
        }
        return try fields.reduce(0.0) { total, field in
            guard let part = Double(field), part.isFinite, part >= 0 else { throw Failure("Invalid CPU time.") }
            return total * 60 + part
        }
    }

    static func observe(_ url: URL) async throws {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        let previous = Set(NSWorkspace.shared.runningApplications.map(\.processIdentifier))
        let started = now
        let app = try await NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        let pid = app.processIdentifier
        let expected = url.appendingPathComponent("Contents/MacOS/ProlinkDesktop")
        guard pid > 0, !previous.contains(pid),
              app.executableURL?.resolvingSymlinksInPath().path == expected.resolvingSymlinksInPath().path else {
            throw Failure("Launch Services returned a different application or existing process.")
        }
        // Clean up only this newly created test process if any assertion fails.
        defer { if !app.isTerminated { _ = app.forceTerminate() } }
        #if arch(arm64)
        let native = CPU_TYPE_ARM64
        #else
        let native = CPU_TYPE_X86_64
        #endif
        while !app.isTerminated && !visible(app) && now - started < 20 {
            try await Task.sleep(for: .milliseconds(150))
        }
        guard !app.isTerminated, visible(app), Int(app.executableArchitecture) == Int(native) else {
            throw Failure("No regular, native Prolink window appeared within 20 seconds.")
        }
        let launch = now - started
        try await Task.sleep(for: .seconds(3))
        let first = try cpuSeconds(pid)
        let begin = now
        try await Task.sleep(for: .seconds(6))
        guard !app.isTerminated, visible(app) else { throw Failure("The new window disappeared.") }
        let used = try cpuSeconds(pid) - first
        let percent = used * 100 / (now - begin)
        let requested = now
        guard app.terminate() else { throw Failure("Normal Quit was rejected.") }
        while !app.isTerminated && now - requested < 8 {
            try await Task.sleep(for: .milliseconds(100))
        }
        guard app.isTerminated else { throw Failure("Normal Quit did not finish in eight seconds.") }
        print(String(format: "Finder launch %.2f s, idle CPU %.1f%% of one core, Quit %.2f s",
                     launch, percent, now - requested))
        guard percent >= 0 && percent < 25 else { throw Failure("Unexpected CPU use at idle.") }
    }

    static func main() async {
        do {
            guard CommandLine.arguments.count == 2 else { throw Failure("Expected one app bundle.") }
            try await observe(URL(fileURLWithPath: CommandLine.arguments[1]).resolvingSymlinksInPath())
        } catch {
            FileHandle.standardError.write(Data("Normal launch check failed: \(error)\n".utf8))
            exit(1)
        }
    }
}
