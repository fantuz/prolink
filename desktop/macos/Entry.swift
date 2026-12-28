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
            let app = NSApplication.shared
            let delegate = Delegate()
            app.delegate = delegate
            app.setActivationPolicy(.regular)
            withExtendedLifetime(delegate) { app.run() }
        } catch { fail(error) }
    }
}

@MainActor
final class Delegate: NSObject, NSApplicationDelegate {
    let session = Session()

    private var mainWindow: NSWindow?

    // Launch Services can finish launching the process without restoring a
    // SwiftUI scene. Own exactly one window, including on a fresh Finder launch.
    func applicationDidFinishLaunching(_ notification: Notification) {
        let options = Launcher.options!
        if options.smoke { smokeProgress("application launched") }
        installMenus()
        let controller = NSHostingController(rootView: Workspace(model: session))
        let window = NSWindow(contentViewController: controller)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        window.title = "Prolink Desktop"
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentMinSize = NSSize(width: 780, height: 520)
        window.setContentSize(NSSize(width: 955, height: 680))
        window.center()
        if !options.smoke { window.setFrameAutosaveName("ProlinkDesktop") }
        mainWindow = window
        present(window)

        Task {
            do {
                try await session.validateStartup()
                session.navigate(options.initial)
                session.validated = true
                if options.smoke {
                    smokeProgress("helper validated")
                    try await smokeTest(session, window: window)
                    smokeProgress("complete")
                    NSApp.terminate(nil)
                }
            } catch {
                if options.smoke { Launcher.fail(error) }
                session.startupError = error.localizedDescription
            }
        }
    }

    private func present(_ window: NSWindow) {
        if window.isMiniaturized { window.deminiaturize(nil) }
        // A saved frame can point at a display that is no longer connected.
        if !NSScreen.screens.contains(where: { $0.visibleFrame.intersects(window.frame) }) {
            window.center()
        }
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        if !window.isVisible { window.orderFrontRegardless() }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if let mainWindow { present(mainWindow) }
        return false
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
private func installMenus() {
    let bar = NSMenu()
    @MainActor func section(_ title: String) -> NSMenu {
        let item = NSMenuItem()
        bar.addItem(item)
        let menu = NSMenu(title: title)
        item.submenu = menu
        return menu
    }
    let app = section("Prolink Desktop")
    app.addItem(withTitle: "About Prolink Desktop", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
    app.addItem(.separator())
    app.addItem(withTitle: "Hide Prolink Desktop", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
    let hideOthers = app.addItem(withTitle: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
    hideOthers.keyEquivalentModifierMask = [.command, .option]
    app.addItem(withTitle: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
    app.addItem(.separator())
    app.addItem(withTitle: "Quit Prolink Desktop", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    let edit = section("Edit")
    for (name, key) in [("Undo", "z"), ("Redo", "Z"), ("Cut", "x"), ("Copy", "c"), ("Paste", "v"), ("Select All", "a")] {
        let selector = name == "Select All" ? "selectAll:" : name.lowercased() + ":"
        edit.addItem(withTitle: name, action: NSSelectorFromString(selector), keyEquivalent: key)
    }
    let windows = section("Window")
    windows.addItem(withTitle: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
    windows.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
    windows.addItem(withTitle: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
    NSApp.mainMenu = bar
    NSApp.windowsMenu = windows
}

private func smokeProgress(_ step: String) {
    FileHandle.standardError.write(Data("Prolink smoke: \(step)\n".utf8))
}

// Used only when explicitly launched by packaging. Exercise the production
// view model with the real CLI, a loopback demo and an empty classic export.
@MainActor
func smokeTest(_ model: Session, window: NSWindow) async throws {
    func waitForResult() async throws {
        for _ in 0..<300 {
            if !model.busy { return }
            try await Task.sleep(for: .milliseconds(40))
        }
        model.stop()
        throw DesktopError("Offline smoke test timed out.")
    }

    @MainActor func visible() -> Bool {
        window.isVisible && window.canBecomeMain && !window.isMiniaturized &&
            window.contentViewController?.view.window === window
    }
    for _ in 0..<125 {
        if visible() { break }
        try await Task.sleep(for: .milliseconds(40))
    }
    try check(visible(), "Main window visibility failed (visible \(window.isVisible), eligible \(window.canBecomeMain)).")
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
    try check(visible(), "The desktop window disappeared during the smoke test.")
    if let file = Launcher.options.result {
        try Data("PROLINK DESKTOP SMOKE OK\n".utf8).write(to: file, options: .withoutOverwriting)
    }
}
