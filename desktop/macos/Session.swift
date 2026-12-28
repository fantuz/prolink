// SPDX-License-Identifier: GPL-3.0-only
import AppKit
import SwiftUI
import UniformTypeIdentifiers

enum Pane: String, CaseIterable, Identifiable {
    case welcome = "Overview", find = "Find decks", checkUSB = "Check USB export"
    case share = "Share export", test = "Test Deck", virtual = "Virtual CDJ"
    var id: Self { self }
    var symbol: String {
        switch self {
        case .welcome: return "square.grid.2x2"
        case .find: return "dot.radiowaves.left.and.right"
        case .checkUSB: return "externaldrive.badge.checkmark"
        case .share: return "square.and.arrow.up"
        case .test: return "music.note.list"
        case .virtual: return "opticaldisc"
        }
    }
}

@MainActor
final class Session: ObservableObject {
    @Published var pane: Pane = .welcome
    @Published var validated = false
    @Published var startupError: String?
    @Published private(set) var busy = false
    @Published private(set) var stopping = false
    @Published private(set) var status = "Ready. No LINK service is running."
    @Published private(set) var failed = false
    @Published private(set) var adapters: [Adapter] = []
    @Published var selected: Adapter? { didSet { decks = [] } }
    @Published private(set) var decks: [Deck] = []
    @Published private(set) var export: URL?
    @Published var analysis = false {
        didSet { report = nil; reportData = nil }
    }
    @Published private(set) var report: ExportReport?
    @Published var preferred = 0
    @Published var extended = false
    @Published var confirmation: ShareRequest?
    @Published private(set) var log = ""
    @Published private(set) var demo = false
    @Published private(set) var library: URL?
    @Published private(set) var tracks: [TestDeckReport.Entry] = []
    @Published var row: Int?
    @Published var query = ""
    @Published private(set) var details = ""
    @Published var countCategories = false
    @Published var seconds = 45
    @Published private(set) var live = LiveState()

    var onStopped: (() -> Void)?
    private var control: Control?
    private var reportData: Data?
    private var service: Service?
    var loaded: Bool { demo || library != nil }
    var selectedEntry: TestDeckReport.Entry? {
        guard let row, tracks.indices.contains(row) else { return nil }
        return tracks[row]
    }
    var activity: String {
        if stopping { return "Stopping" }
        switch service {
        case .monitor: return "Listen only"
        case .share: return live.started ? "Sharing" : "Checking export"
        case .virtual: return "Loopback"
        case nil: return busy ? "Working" : "Idle"
        }
    }

    func navigate(_ destination: Pane) {
        guard !busy, destination != pane else { return }
        pane = destination
        decks = []
        live = LiveState()
        status = "Ready. No LINK service is running."
        failed = false
    }

    // Validation also owns a child process. Quit must cancel and reap it,
    // including a Quit received while its --version call is still starting.
    func validateStartup() async throws {
        let owner = Control()
        control = owner
        busy = true
        defer { finish() }
        try await Task.detached { try Helper(owner).validate() }.value
        try check(!owner.cancelled, "Cancelled.")
    }

    private func finish() {
        busy = false
        stopping = false
        service = nil
        control = nil
        let reply = onStopped
        onStopped = nil
        reply?()
    }

    func stop() {
        guard busy, !stopping else { return }
        stopping = true
        control?.cancel()
        if case .share = service {
            status = "Stopping sharing and waiting for eject…"
        } else {
            status = "Stopping…"
        }
    }

    private func update(_ value: LiveState, service: Service) {
        if live == value { return }
        live = value
        if case .monitor = service { decks = value.decks }
        if case .share = service { log = value.log.joined(separator: "\n") }
        if !stopping { status = value.status(service) }
    }

    // The window owns exactly one helper task. The final callback runs only
    // after stdout and stderr close and the child has been reaped.
    private func run<T>(_ message: String, service: Service? = nil,
                        work: @escaping (Helper) throws -> T, done: @escaping (T) -> Void) {
        guard !busy else { return }
        let owner = Control()
        control = owner
        self.service = service
        live = LiveState()
        busy = true
        failed = false
        status = message
        let pump = Task { [weak self] in
            guard let service else { return }
            while !Task.isCancelled {
                if let value = owner.take() { self?.update(value, service: service) }
                try? await Task.sleep(for: .milliseconds(150))
            }
        }
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                Result { try work(Helper(owner)) }
            }.value
            pump.cancel()
            if let service, let last = owner.take() { update(last, service: service) }
            if case .monitor = service { decks = [] }
            switch result {
            case .success(let response):
                done(response)
            case .failure(let error):
                failed = !stopping
                status = labelText(error.localizedDescription)
                if case .share = service {
                    failed = true
                    status += " Check the decks before unplugging."
                }
            }
            finish()
        }
    }

    func refresh() {
        selected = nil
        adapters = []
        run("Checking local Ethernet adapters…", work: { try $0.adapters() }) { rows in
            self.adapters = rows
            self.status = rows.isEmpty
                ? "No eligible wired adapter. Check the cable and use a single IPv4 address."
                : "Choose the adapter connected to the DJ switch."
        }
    }

    func listen(continuous: Bool) {
        guard let adapter = selected else { return }
        decks = []
        if continuous {
            run("Starting listen-only monitor…", service: .monitor, work: { try $0.watch(adapter) }) { result in
                self.status = result.status(.monitor, finished: true)
            }
        } else {
            run("Listening for 12 seconds on \(adapter.label)…", work: { try $0.scan(adapter) }) { rows in
                self.decks = rows
                self.status = rows.isEmpty ? "No decks heard. Check the cable and switch." : "\(rows.count) decks found."
            }
        }
    }

    func chooseFolder(forTest: Bool = false) {
        guard !busy else { return }
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.message = "Select the export folder containing PIONEER."
        panel.prompt = "Choose export"
        guard panel.runModal() == .OK, let folder = panel.url else { return }
        if forTest {
            useLibrary(folder)
        } else {
            export = folder
            report = nil
            reportData = nil
            log = ""
            failed = false
            status = "Export selected. Sharing is off."
        }
    }

    func inspect() {
        guard let folder = export else { return }
        report = nil
        reportData = nil
        let includeAnalysis = analysis
        run("Checking the export locally…", work: { try $0.inspect(folder, analysis: includeAnalysis) }) { result in
            self.report = result.0
            self.reportData = result.1
            self.status = result.0.summary
            self.failed = result.0.counts.errors > 0
        }
    }

    func save() {
        guard let reportData, !busy else { return }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "prolink-export-report.json"
        panel.allowedContentTypes = [.json]
        panel.message = "Choose a new filename. A report may contain track paths."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try reportData.write(to: url, options: .withoutOverwriting)
            status = "Report saved. Review track paths before sharing it."
            failed = false
        } catch {
            failed = true
            status = "Could not create the report. Choose a new, writable filename."
        }
    }

    func confirmShare() {
        guard let export, let selected, !busy else { return }
        confirmation = ShareRequest(adapter: selected, folder: export, preferred: preferred, extended: extended)
    }

    func startSharing(_ request: ShareRequest) {
        guard !busy, request.adapter == selected, request.folder == export else { return }
        log = ""
        run("Checking the classic library before sharing…", service: .share,
            work: { try $0.share(request) }) { result in
            self.log = result.log.joined(separator: "\n")
            self.status = result.status(.share, finished: true)
            self.failed = !result.ejected || result.pendingMounts != nil
        }
    }

    func useLibrary(_ folder: URL?) {
        guard !busy else { return }
        library = folder
        demo = folder == nil
        tracks = []
        row = nil
        query = ""
        browse()
    }

    func browse(_ selection: [String] = []) {
        guard loaded, !busy else { return }
        let folder = library
        details = ""
        if selection.first != "--track" { tracks = []; row = nil }
        run("Requesting a private loopback test…", work: { try $0.browse(folder, selection: selection) }) { result in
            if let load = result.load {
                self.details = load.summary
                self.status = "Audio ranges received. Playback still needs a deck test."
            } else {
                self.tracks = result.rows
                self.details = "Deck menus   " + result.menus.map { labelText($0.title) }.joined(separator: " · ")
                self.status = "Showing \(result.rows.count) of \(result.entries_returned_by_server) entries."
            }
        }
    }

    func search() {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !term.isEmpty { browse(["--search=" + String(term.prefix(256))]) }
    }

    func virtual() {
        let count = countCategories, duration = seconds
        let kind = Service.virtual(count: count)
        run("Starting local player 2…", service: kind,
            work: { try $0.virtual(count: count, seconds: duration) }) { output in
            self.live = output
            self.status = output.status(kind, finished: true)
        }
    }
}
