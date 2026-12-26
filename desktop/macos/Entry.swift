// SPDX-License-Identifier: GPL-3.0-only
import SwiftUI
import AppKit

struct Options {
    var initial: Pane = .welcome
    var smoke = false
    var result: URL?
    var selfTest = false

    init(_ arguments: [String] = []) throws {
        var args = arguments.makeIterator()
        while let option = args.next() {
            if option.hasPrefix("-psn_") { continue }
            if option == "--role" || option.hasPrefix("--role=") {
                let name = option == "--role" ? args.next() : String(option.dropFirst(7))
                switch name {
                case "share": initial = .find
                case "test-deck": initial = .test
                case "virtual-cdj": initial = .virtual
                default: throw DesktopError("Choose share, test-deck or virtual-cdj.")
                }
            } else if option == "--self-test" {
                selfTest = true
            } else if option == "--smoke-test" {
                smoke = true
            } else if option == "--smoke-result", let path = args.next(), !path.isEmpty {
                result = URL(fileURLWithPath: path)
            } else {
                throw DesktopError("Unknown option. Run ProlinkDesktop --help for usage.")
            }
        }
        try check(!selfTest || !smoke, "Choose one test mode.")
        try check(result == nil || smoke, "--smoke-result requires --smoke-test.")
    }
}

@main @MainActor
enum Launcher {
    static var options: Options!
    static let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "unknown"

    static func fail(_ error: Error) -> Never {
        FileHandle.standardError.write(Data((error.localizedDescription + "\n").utf8))
        exit(1)
    }

    static func main() {
        do {
            let args = Array(CommandLine.arguments.dropFirst())
            if args == ["--help"] || args == ["-h"] {
                print("ProlinkDesktop [--role share|test-deck|virtual-cdj] [--self-test | --smoke-test [--smoke-result FILE]]")
                return
            }
            if args == ["--version"] { print("Prolink Desktop \(version)"); return }
            options = try Options(args)
            if options.selfTest {
                try Helper(Control()).validate()
                return
            }
            if options.smoke { smokeProgress("starting app") }
            DesktopApp.main()
        } catch { fail(error) }
    }
}

@MainActor
final class Delegate: NSObject, NSApplicationDelegate {
    let session = Session()

    // A view task can disappear during state restoration. Keep validation and
    // the launch check alive for the application lifetime on both launch paths.
    func applicationDidFinishLaunching(_ notification: Notification) {
        let options = Launcher.options!
        if options.smoke {
            smokeProgress("application launched")
            NSApplication.shared.activate()
        }
        Task {
            do {
                try await Task.detached {
                    try Helper(Control()).validate()
                }.value
                session.navigate(options.initial)
                session.validated = true
                if options.smoke {
                    smokeProgress("helper validated")
                    try await smokeTest(session)
                    smokeProgress("complete")
                    NSApp.terminate(nil)
                }
            } catch {
                if options.smoke { Launcher.fail(error) }
                session.startupError = error.localizedDescription
            }
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard session.busy else { return .terminateNow }
        session.onStopped = { sender.reply(toApplicationShouldTerminate: true) }
        session.stop()
        return .terminateLater
    }
}

@MainActor
private struct DesktopApp: App {
    @NSApplicationDelegateAdaptor(Delegate.self) private var delegate
    var body: some Scene {
        Window("Prolink Desktop", id: "desktop") {
            Workspace(model: delegate.session)
        }
        .defaultSize(width: 955, height: 680)
        .windowResizability(.contentMinSize)
        .defaultLaunchBehavior(.presented)
        .restorationBehavior(Launcher.options.smoke ? .disabled : .automatic)
    }
}

private func smokeProgress(_ step: String) {
    FileHandle.standardError.write(Data("Prolink smoke: \(step)\n".utf8))
}

// Used only when explicitly launched by packaging. Exercise the production
// view model with the real CLI, a loopback demo and an empty classic export.
@MainActor
func smokeTest(_ model: Session) async throws {
    func waitForResult() async throws {
        for _ in 0..<300 {
            if !model.busy { return }
            try await Task.sleep(for: .milliseconds(40))
        }
        model.stop()
        throw DesktopError("Offline smoke test timed out.")
    }

    for _ in 0..<125 {
        if NSApp.windows.contains(where: { $0.isVisible && $0.canBecomeMain }) { break }
        try await Task.sleep(for: .milliseconds(40))
    }
    try check(NSApp.windows.contains { $0.isVisible && $0.canBecomeMain }, "No visible desktop window.")
    smokeProgress("visible window")
    for pane in Pane.allCases {
        model.navigate(pane)
        try await Task.sleep(for: .milliseconds(80))
        try check(model.pane == pane && !model.busy && !model.countCategories &&
                  model.confirmation == nil && model.selected == nil && !model.loaded, "Unexpected startup activity.")
    }
    smokeProgress("idle roles")
    model.navigate(.test)
    model.useLibrary(nil)
    try await waitForResult()
    try check(model.demo && model.tracks.count == 3, "Demo did not load. \(model.status)")
    smokeProgress("demo tracks")
    model.row = 0
    guard let selection = model.selectedEntry?.selection else { throw DesktopError("Missing demo track.") }
    model.browse(selection)
    try await waitForResult()
    try check(model.details.contains("NFS reads"), "No demo audio reads. \(model.status)")

    smokeProgress("demo audio")
    let files = FileManager.default
    let root = files.temporaryDirectory.appendingPathComponent("Prolink smoke \(UUID())", isDirectory: true)
    try files.createDirectory(at: root, withIntermediateDirectories: false)
    defer { try? files.removeItem(at: root) }
    try await Task.detached {
        let helper = try Helper(Control())
        _ = try helper.adapters()
        let (report, _) = try helper.inspect(root, analysis: false)
        try check(!report.classic_inspected && report.counts.errors == 1, "Missing catalog went undetected.")
        let catalog = root.appendingPathComponent("PIONEER/rekordbox")
        try FileManager.default.createDirectory(at: catalog, withIntermediateDirectories: true)
        var data = Data(count: 4096)
        data[5] = 16
        data[8] = 1
        try data.write(to: catalog.appendingPathComponent("export.pdb"), options: .withoutOverwriting)
    }.value
    smokeProgress("offline export check")
    model.useLibrary(root)
    try await waitForResult()
    try check(!model.demo && model.tracks.isEmpty && model.row == nil && !model.failed,
              "Unexpected synthetic library result. \(model.status)")
    smokeProgress("empty synthetic export")
    if let file = Launcher.options.result {
        try Data("PROLINK DESKTOP SMOKE OK\n".utf8).write(to: file, options: .withoutOverwriting)
    }
}
