// SPDX-License-Identifier: GPL-3.0-only
// Foundation-only checks. The test subprocess is this executable. No network,
// external helpers, clock devices, user exports or signing identities.
import Foundation

private func rejects(_ body: () throws -> Void) throws {
    do { try body() } catch is DesktopError { return }
    throw DesktopError("Expected to reject invalid input.")
}

private func bytes(_ string: String) -> Data { Data(string.utf8) }

private let started = #"{"schema_version":1,"event":"started"}"#
private let linked = #"{"schema_version":1,"event":"linked","server":17,"categories":8}"#

@main
enum Checks {
    static func main() throws {
        if CommandLine.arguments.count > 1 {
            switch CommandLine.arguments[1] {
            case "pipes":
                FileHandle.standardError.write(Data(count: 256 * 1024))
                print("ok")
            case "overflow": FileHandle.standardOutput.write(Data(count: Runner.limit + 1))
            case "partial": FileHandle.standardOutput.write(bytes(started))
            case "timeout": Thread.sleep(forTimeInterval: 4)
            case "owner":
                print("announcing as device 3")
                print("press LINK on a CDJ; we should be listed as a source")
                _ = FileHandle.standardInput.readDataToEndOfFile()
                print("media ejected; stopped")
            default: throw DesktopError("Unknown test command.")
            }
            return
        }
        try network()
        try library()
        try events()
        try processes()
        print("Swift adapter, export, loopback, stream and process checks passed.")
    }

    static func network() throws {
        let wired = Adapter.activeEthernet("""
        en0: flags=99
            media: autoselect (IEEE 802.11)
            status: active
        en1: flags=99
            media: autoselect (1000baseT <full-duplex>)
            status: active
        en2: flags=99
            media: 10Gbase-T
            status: inactive
        """)
        try check(wired == ["en1"])
        let iface = #"{"name":"en1","index":4,"address":"169.254.1.2","netmask":"255.255.0.0"}"#
        func list(_ rows: String) throws -> [Adapter] {
            try Adapter.eligible(bytes(#"{"schema_version":1,"interfaces":[\#(rows)]}"#), wired: wired)
        }
        let available = try list(iface)
        try check(available.count == 1)
        try check(try list(iface + "," + iface).isEmpty)
        try rejects { _ = try list(iface.replacingOccurrences(of: "169.", with: "256.")) }
        let folder = URL(fileURLWithPath: "/tmp/DJ set")
        let request = ShareRequest(adapter: available[0], folder: folder, preferred: 3, extended: true)
        try check(try request.arguments() == ["--interface", "en1", "serve", "--usb", folder.path,
                                              "--stop-on-stdin-eof", "--number", "3", "--generation", "0x64"])
        try rejects {
            _ = try ShareRequest(adapter: available[0], folder: folder, preferred: 5, extended: true).arguments()
        }
        let row = #"{"number":1,"name":"CDJ","mac":"00:01:02:03:04:05","address":"169.254.1.4"}"#
        func snapshot(_ rows: String) throws -> [Deck] {
            try Deck.snapshot(bytes(#"{"schema_version":1,"devices":[\#(rows)]}"#))
        }
        try check(try snapshot(row).count == 1)
        try rejects { _ = try snapshot(row + "," + row) }
        try rejects { _ = try Deck.snapshot(bytes(#"{"schema_version":2,"devices":[]}"#)) }
        try check(labelText("a\nb") == "a b")
    }

    static func library() throws {
        let document = """
        {"schema_version":1,"format":"classic","classic_inspected":true,"tracks":3,"playlists":1,
         "analysis_validation_budget_exhausted":false,"one_library_detected":false,
         "counts":{"errors":0,"warnings":1,"information":0,"omitted_findings":0},
         "findings":[{"severity":"warning","message":"Missing optional data"}]}
        """
        try check(try ExportReport.validated(bytes(document)).canShare)
        let blocked = document.replacingOccurrences(of: "true", with: "false")
        try check(try !ExportReport.validated(bytes(blocked)).canShare)
        try rejects {
            _ = try ExportReport.validated(bytes(document.replacingOccurrences(of: "warnings\":1", with: "warnings\":0")))
        }
        let response = """
        {"schema_version":1,"mode":"loopback","demo":true,"menus":[],"entries_returned_by_server":0,
         "rows":[],"load":{"title":"Demo","artist":"DJ","size":4096,"cue_response_bytes":0,
         "beat_grid_response_bytes":0,"reads":[{"offset":0,"bytes":4096}]}}
        """
        _ = try TestDeckReport.validated(bytes(response), demo: true, loading: true)
        try rejects { _ = try TestDeckReport.validated(bytes(response), demo: false, loading: true) }
        try rejects {
            let overshoot = response.replacingOccurrences(of: "offset\":0", with: "offset\":1")
            _ = try TestDeckReport.validated(bytes(overshoot), demo: true, loading: true)
        }
    }

    static func events() throws {
        var live = LiveState()
        let local = Service.virtual(count: true)
        try rejects { try live.consume(bytes(linked), for: local) }
        try live.consume(bytes(started), for: local)
        try rejects { try live.consume(bytes(linked), for: .virtual(count: false)) }
        try live.consume(bytes(linked), for: local)
        try check(live.categories == 8 && live.server == 17)
        try rejects { try live.consume(bytes(linked), for: local) }
        live = LiveState()
        try live.consume(bytes("media ejected; stopped"), for: .share, diagnostic: true)
        try live.consume(bytes("prefix media ejected; stopped"), for: .share)
        try check(!live.ejected)
        try live.consume(bytes("sharing stopped; waiting for deck eject timed out (pending mounts: 3)"), for: .share)
        try check(live.pendingMounts == 3 && !live.ejected)
        for _ in 0..<100 { try live.consume(bytes("test"), for: .share, diagnostic: true) }
        try check(live.log.count == 80)
    }

    static func processes() throws {
        let executable = URL(fileURLWithPath: CommandLine.arguments[0])
        let runner = Runner(control: Control())
        try check(try runner.run(executable, ["pipes"]).data == bytes("ok\n"))
        try rejects { _ = try runner.run(executable, ["overflow"]) }
        try rejects { _ = try runner.run(executable, ["partial"], service: .virtual(count: false)) }
        try rejects { _ = try runner.run(executable, ["timeout"], timeout: 0.1) }
        // Quit during the initial version check must not wait for its timeout.
        let startup = Control()
        let begin = ProcessInfo.processInfo.systemUptime
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.2) { startup.cancel() }
        try rejects { _ = try Runner(control: startup).run(executable, ["timeout"], timeout: 5) }
        try check(startup.cancelled && ProcessInfo.processInfo.systemUptime - begin < 3,
                  "Startup cancellation left a helper running.")
        // Closing the owner's pipe must let the child report a clean eject.
        let control = runner.control
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.5) { control.cancel() }
        let result = try runner.run(executable, ["owner"], service: .share).live
        try check(result.started && result.player == 3 && result.ejected)
        try rejects { _ = try runner.run(executable, ["pipes"]) }
    }
}
