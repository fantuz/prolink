// SPDX-License-Identifier: GPL-3.0-only
import Foundation

struct Helper {
    let executable: URL
    let runner: Runner

    init(_ control: Control, bundle: Bundle = .main) throws {
        guard let resources = bundle.resourceURL else { throw DesktopError("Missing app resources.") }
        let root = resources.resolvingSymlinksInPath()
        let path = root.appendingPathComponent("helpers/prolink")
        try check(path.resolvingSymlinksInPath().path == path.path &&
                  FileManager.default.isExecutableFile(atPath: path.path),
                  "Use the complete Prolink Desktop app with its bundled helper.")
        executable = path
        runner = Runner(control: control)
    }

    func validate() throws {
        let version = try String(contentsOf: executable.deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("VERSION"), encoding: .ascii)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let output = try runner.run(executable, ["--version"], timeout: 5).data
        try check(version == (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) &&
                  String(decoding: output, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines) == "prolink \(version)",
                  "The CLI version does not match this app. Reinstall the complete bundle.")
    }

    func adapters() throws -> [Adapter] {
        let config = try runner.run(URL(fileURLWithPath: "/sbin/ifconfig"), ["-a"], timeout: 5)
        let wired = Adapter.activeEthernet(String(decoding: config.data, as: UTF8.self))
        let report = try runner.run(executable, ["interfaces", "--json"])
        return try Adapter.eligible(report.data, wired: wired)
    }

    func confirm(_ adapter: Adapter) throws {
        let available = try adapters()
        try check(available.contains(adapter) && adapter.stillConnected(),
                  "Adapter or address changed. Refresh adapters and select the wired connection again.")
    }

    func scan(_ adapter: Adapter) throws -> [Deck] {
        try confirm(adapter)
        let output = try runner.run(executable, ["--interface", adapter.name, "devices", "--json", "--seconds", "12"],
                                    timeout: 20, adapter: adapter)
        try confirm(adapter)
        return try Deck.snapshot(output.data)
    }

    func inspect(_ folder: URL, analysis: Bool) throws -> (ExportReport, Data) {
        var args = ["doctor", "--json"]
        if analysis { args.append("--check-analysis") }
        let data = try runner.run(executable, args + ["--", folder.path], timeout: 90, doctor: true).data
        return (try ExportReport.validated(data), data)
    }

    func browse(_ folder: URL?, selection: [String] = []) throws -> TestDeckReport {
        if let folder {
            let database = folder.appendingPathComponent("PIONEER/rekordbox/export.pdb")
            try check(FileManager.default.fileExists(atPath: database.path),
                      "Choose a folder containing PIONEER/rekordbox/export.pdb.")
        }
        let source = folder.map { ["--", $0.path] } ?? ["--demo"]
        let data = try runner.run(executable, ["test-deck"] + selection + source, timeout: 32).data
        return try TestDeckReport.validated(data, demo: folder == nil, loading: selection.first == "--track")
    }

    func watch(_ adapter: Adapter) throws -> LiveState {
        try confirm(adapter)
        return try runner.run(executable, ["--interface", adapter.name, "devices", "--watch", "--json",
                                           "--stop-on-stdin-eof"], timeout: 8, service: .monitor, adapter: adapter).live
    }

    func share(_ request: ShareRequest) throws -> LiveState {
        let (report, _) = try inspect(request.folder, analysis: false)
        try check(report.canShare, "Sharing blocked. Check USB export for a valid classic library with no errors.")
        try confirm(request.adapter)
        return try runner.run(executable, request.arguments(), timeout: 35,
                              service: .share, adapter: request.adapter).live
    }

    func virtual(count: Bool, seconds: Int) throws -> LiveState {
        try check((5...120).contains(seconds))
        var args = ["virtual-cdj", "--seconds", String(seconds), "--stop-on-stdin-eof"]
        if count { args.append("--root-count") }
        return try runner.run(executable, args, timeout: Double(seconds + 3), service: .virtual(count: count)).live
    }
}

struct ShareRequest: Identifiable {
    let id = UUID()
    let adapter: Adapter
    let folder: URL
    let preferred: Int
    let extended: Bool

    var number: String { preferred == 0 ? "Auto (1–4)" : String(preferred) }
    func arguments() throws -> [String] {
        try check((0...4).contains(preferred), "Choose Auto or player 1–4.")
        var args = ["--interface", adapter.name, "serve", "--usb", folder.path, "--stop-on-stdin-eof"]
        if preferred != 0 { args += ["--number", String(preferred)] }
        if extended { args += ["--generation", "0x64"] }
        return args
    }
}
