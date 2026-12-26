// SPDX-License-Identifier: GPL-3.0-only
// Only the bundled CLI speaks LINK. Decode its versioned, bounded reports here.
import Foundation

struct DesktopError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

func check(_ condition: Bool, _ message: String = "Unexpected Prolink report.") throws {
    if !condition { throw DesktopError(message) }
}

func labelText(_ value: String, limit: Int = 512) -> String {
    String(String.UnicodeScalarView(value.unicodeScalars.prefix(limit).map {
        CharacterSet.controlCharacters.contains($0) ? Unicode.Scalar(32)! : $0
    }))
}

protocol Report: Decodable { var schema_version: Int { get } }

extension Report {
    static func parse(_ data: Data) throws -> Self {
        guard let result = try? JSONDecoder().decode(Self.self, from: data),
              result.schema_version == 1 else {
            throw DesktopError("Unexpected Prolink report. Check the bundled helper.")
        }
        return result
    }
}

private func octets(_ value: String) throws -> [UInt8] {
    let pieces = value.split(separator: ".", omittingEmptySubsequences: false)
    let numbers = pieces.compactMap { UInt8($0) }
    try check(numbers.count == 4 && numbers.map(String.init).joined(separator: ".") == value,
              "Invalid IPv4 address.")
    return numbers
}

struct Adapter: Hashable, Decodable {
    let name: String
    let index: UInt32
    let address, netmask: String
    var label: String { "\(name)  ·  \(address)" }

    static func activeEthernet(_ configuration: String) -> Set<String> {
        var names = Set<String>()
        var current: String?
        var ethernet = false, active = false
        for line in configuration.split(separator: "\n") {
            if line.first?.isWhitespace == false {
                let name = String(line.prefix { $0 != ":" })
                current = name.range(of: #"^en[0-9]+$"#, options: .regularExpression) != nil ? name : nil
                ethernet = false
                active = false
            } else if let current {
                let field = line.trimmingCharacters(in: .whitespaces)
                if field.hasPrefix("media:") {
                    ethernet = field.lowercased().range(of: #"\b[0-9][0-9a-z-]*base[0-9a-z-]*\b"#,
                                                        options: .regularExpression) != nil
                }
                if field == "status: active" { active = true }
                if active && ethernet { names.insert(current) }
            }
        }
        return names
    }

    static func eligible(_ data: Data, wired: Set<String>) throws -> [Self] {
        struct Interfaces: Report {
            let schema_version: Int
            let interfaces: [Adapter]
        }
        let rows = try Interfaces.parse(data).interfaces
        var candidates: [Adapter] = []
        for row in rows {
            try check(row.index > 0 && !row.name.isEmpty && row.name.utf8.count <= 256
                      && labelText(row.name) == row.name, "Invalid adapter identity.")
            let address = try octets(row.address)
            _ = try octets(row.netmask)
            if wired.contains(row.name) && address[0] != 127 && address[0] < 224 && address[0] != 0 {
                candidates.append(row)
            }
        }
        let groups = Dictionary(grouping: candidates, by: \.name)
        return candidates.filter { groups[$0.name]?.count == 1 }
    }
}

struct Deck: Decodable, Identifiable, Equatable {
    let number: UInt8
    let name, mac, address: String
    var id: String { mac.lowercased() }

    static func snapshot(_ data: Data) throws -> [Deck] {
        struct Snapshot: Report {
            let schema_version: Int
            let devices: [Deck]
        }
        let rows = try Snapshot.parse(data).devices
        try check(rows.count <= 512 && Set(rows.map(\.id)).count == rows.count,
                  "Too many devices or duplicate deck identities.")
        for row in rows {
            try check(row.number > 0 && row.id.range(of: #"^([0-9a-f]{2}:){5}[0-9a-f]{2}$"#,
                                                    options: .regularExpression) != nil)
            _ = try octets(row.address)
        }
        return rows.sorted { ($0.number, $0.id) < ($1.number, $1.id) }
    }
}

struct ExportReport: Report {
    struct Counts: Decodable {
        let errors, warnings, information, omitted_findings: Int
    }
    struct Finding: Decodable {
        enum Severity: String, Decodable { case error, warning, info }
        let severity: Severity
        let message: String
        let relative_path: String?
    }
    let schema_version: Int
    let format: String
    let classic_inspected, one_library_detected, analysis_validation_budget_exhausted: Bool
    let tracks, playlists: Int
    let counts: Counts
    let findings: [Finding]

    static func validated(_ data: Data) throws -> Self {
        let result = try parse(data)
        try check(result.tracks >= 0 && result.playlists >= 0 &&
                  ["none", "classic", "one_library", "both"].contains(result.format))
        let counts = result.counts
        let totals = [counts.errors, counts.warnings, counts.information]
        let kinds: [Finding.Severity] = [.error, .warning, .info]
        try check(result.findings.count <= 500 && (totals + [counts.omitted_findings])
            .allSatisfy { (0...Int.max / 4).contains($0) })
        for (kind, total) in zip(kinds, totals) {
            try check(result.findings.filter { $0.severity == kind }.count <= total)
        }
        try check(totals.reduce(0, +) == result.findings.count + counts.omitted_findings,
                  "The finding counts do not match the USB report.")
        return result
    }

    var canShare: Bool { classic_inspected && ["classic", "both"].contains(format) && counts.errors == 0 }
    var summary: String {
        "\(labelText(format)) · \(tracks) tracks · \(playlists) playlists · \(counts.errors) errors · \(counts.warnings) warnings"
    }
    var details: String {
        var lines = findings.map {
            "\($0.severity.rawValue.uppercased())   \(labelText($0.message))  \(labelText($0.relative_path ?? ""))"
        }
        if counts.omitted_findings > 0 { lines.append("\(counts.omitted_findings) additional findings omitted.") }
        if analysis_validation_budget_exhausted { lines.append("Analysis limit reached. Some files were skipped.") }
        if one_library_detected { lines.append("OneLibrary detected by filename only.") }
        if !classic_inspected { lines.append("Classic Device Library was not inspected.") }
        return lines.isEmpty ? "No findings in the checks performed." : lines.joined(separator: "\n")
    }
}

struct TestDeckReport: Report {
    struct Entry: Decodable {
        enum Kind: String, Decodable { case track, playlist, folder, menu }
        let kind: Kind
        let id: UInt32
        let title: String
        var selection: [String]? {
            kind == .menu ? nil : ["--" + kind.rawValue, String(id)]
        }
    }
    struct Load: Decodable {
        struct Sample: Decodable { let bytes, offset: UInt64 }
        let title, artist: String
        let size, cue_response_bytes, beat_grid_response_bytes: UInt64
        let reads: [Sample]
        var summary: String {
            let ranges = reads.map { "\($0.bytes) bytes at \($0.offset)" }.joined(separator: ", ")
            return """
            \(labelText(title)) · \(labelText(artist))
            File size   \(size) bytes
            NFS reads   \(ranges)
            Response size   \(cue_response_bytes) cue bytes · \(beat_grid_response_bytes) beat-grid bytes
            """
        }
    }
    let schema_version: Int
    let mode: String
    let demo: Bool?
    let menus, rows: [Entry]
    let entries_returned_by_server: Int
    let load: Load?

    static func validated(_ data: Data, demo: Bool, loading: Bool) throws -> Self {
        let result = try parse(data)
        try check(result.mode == "loopback" && (result.demo ?? false) == demo &&
                  (result.load != nil) == loading && result.rows.count <= 500 &&
                  result.menus.count <= 500 && result.entries_returned_by_server >= result.rows.count,
                  "Unexpected Test Deck response.")
        if let load = result.load {
            try check((1...3).contains(load.reads.count))
            for read in load.reads {
                try check((1...4096).contains(read.bytes) && read.bytes <= load.size &&
                          read.offset <= load.size - read.bytes, "Invalid audio range.")
            }
        }
        return result
    }
}
