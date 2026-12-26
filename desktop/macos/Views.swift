// SPDX-License-Identifier: GPL-3.0-only
import SwiftUI

struct Workspace: View {
    @ObservedObject var model: Session
    @State private var validated = false
    @State private var startupError: String?

    var body: some View {
        ZStack {
            if let startupError {
                ContentUnavailableView("Unable to start Prolink", systemImage: "exclamationmark.triangle",
                                       description: Text(startupError))
            } else if validated {
                console
            } else {
                ProgressView("Checking the bundled Prolink helper…")
            }
        }
        .frame(minWidth: 780, minHeight: 520)
        .task {
            guard !validated, startupError == nil else { return }
            do {
                try await Task.detached {
                    try Helper(Control()).validate()
                }.value
                model.navigate(Launcher.options.initial)
                validated = true
                if Launcher.options.smoke { try await smokeTest(model) }
            } catch {
                if Launcher.options.smoke { Launcher.fail(error) }
                startupError = error.localizedDescription
            }
        }
    }

    private var console: some View {
        NavigationSplitView {
            List(selection: Binding<Pane?>(
                get: { model.pane }, set: { if let pane = $0 { model.navigate(pane) } }
            )) {
                item(.welcome)
                Section("Share / Monitor") {
                    item(.find)
                    item(.checkUSB)
                    item(.share)
                }
                Section("On this Mac") {
                    item(.test)
                    item(.virtual)
                }
            }
            .disabled(model.busy)
            .navigationSplitViewColumnWidth(min: 175, ideal: 198, max: 255)
            .safeAreaInset(edge: .bottom, alignment: .leading) {
                Text("PROLINK   " + Launcher.version).font(.caption.monospaced())
                    .foregroundStyle(.secondary).padding(16)
            }
        } detail: {
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 18) {
                        if model.pane != .welcome {
                            Label(model.pane.rawValue, systemImage: model.pane.symbol)
                                .font(.title.bold()).labelStyle(.titleAndIcon)
                        }
                        switch model.pane {
                        case .welcome: overview
                        case .find: discovery
                        case .checkUSB: inspection
                        case .share: sharing
                        case .test: TestDeckView(model: model)
                        case .virtual: virtual
                        }
                    }
                    .frame(maxWidth: 850, alignment: .leading)
                    .padding(24)
                    .frame(maxWidth: .infinity)
                }
                .id(model.pane)
                Divider()
                statusBar
            }
            .navigationTitle("Prolink Desktop")
        }
        .alert(item: $model.confirmation) { request in
            let mode = request.extended ? "CDJ-3000 generation" : "Standard generation"
            return Alert(
                title: Text("Share this export with decks?"),
                message: Text(verbatim: """
                \(request.folder.path)

                \(request.adapter.label)
                Player \(request.number) · \(mode)

                Decks can browse and read audio files. Only continue on a dedicated wired DJ network.
                """),
                primaryButton: .default(Text("Start sharing")) { model.startSharing(request) },
                secondaryButton: .cancel()
            )
        }
    }

    private func item(_ pane: Pane) -> some View {
        Label(pane.rawValue, systemImage: pane.symbol).tag(pane)
    }

    private var statusBar: some View {
        HStack(spacing: 10) {
            if model.busy {
                ProgressView().controlSize(.small)
            } else {
                Image(systemName: model.failed ? "exclamationmark.triangle.fill" : "circle")
                    .foregroundStyle(model.failed ? Color.orange : .secondary)
            }
            Text(model.activity).fontWeight(.semibold)
            Text(verbatim: model.status).foregroundStyle(.secondary).textSelection(.enabled)
                .lineLimit(3).help(model.status)
            Spacer(minLength: 4)
            if model.busy {
                Button(model.pane == .share ? "Stop sharing" : "Stop") { model.stop() }
                    .keyboardShortcut(.cancelAction).disabled(model.stopping)
            }
        }
        .padding(.horizontal, 18).padding(.vertical, 12)
        .background(.bar)
    }

    private var overview: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                VStack(alignment: .leading, spacing: 8) {
                    Text("PROLINK  /  DESKTOP").font(.caption.monospaced().bold()).tracking(1.5)
                    Text("Choose a role").font(.largeTitle.bold())
                    Text("Nothing is listening or sharing yet.").foregroundStyle(.white.opacity(0.85))
                }
                Spacer()
                Image(systemName: "waveform").font(.system(size: 54, weight: .light))
                    .foregroundStyle(.mint).accessibilityHidden(true)
            }
            .padding(24).foregroundStyle(.white)
            .background(LinearGradient(colors: [Color(red: 0.08, green: 0.13, blue: 0.25),
                                               Color(red: 0.07, green: 0.29, blue: 0.36)],
                                       startPoint: .leading, endPoint: .trailing),
                        in: RoundedRectangle(cornerRadius: 16))
            role(.find, "Share / Monitor", "Listen for decks, check a USB export or share on wired Ethernet.", .blue)
            role(.test, "Test Deck", "Browse the built-in demo or check audio reads from an export.", .teal)
            role(.virtual, "Virtual CDJ", "Test LINK with rekordbox on this Mac. Experimental.", .purple)
        }
    }

    private func role(_ pane: Pane, _ name: String, _ hint: String, _ color: Color) -> some View {
        Button { model.navigate(pane) } label: {
            HStack(spacing: 14) {
                Image(systemName: pane.symbol).font(.title2).foregroundStyle(color)
                    .frame(width: 44, height: 44)
                    .background(color.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
                VStack(alignment: .leading, spacing: 4) {
                    Text(name).font(.headline)
                    Text(hint).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
                Image(systemName: "chevron.right").foregroundStyle(.secondary)
            }
            .padding(14).background(.background, in: RoundedRectangle(cornerRadius: 12))
            .contentShape(Rectangle())
        }.buttonStyle(.plain)
    }

    private var interfacePicker: some View {
        GroupBox {
            HStack {
                Picker("Ethernet", selection: $model.selected) {
                    Text("Select an adapter").tag(Optional<Adapter>.none)
                    ForEach(model.adapters, id: \.self) { adapter in
                        Text(verbatim: adapter.label).tag(Optional(adapter))
                    }
                }.disabled(model.adapters.isEmpty)
                Button("Refresh adapters", systemImage: "arrow.clockwise") { model.refresh() }
            }.padding(8)
        }
    }

    private var exportPicker: some View {
        HStack {
            Image(systemName: "externaldrive").foregroundStyle(.secondary)
            Text(verbatim: model.export?.path ?? "Select the folder containing PIONEER.")
                .lineLimit(2).truncationMode(.middle).help(model.export?.path ?? "")
            Spacer()
            Button("Choose export…") { model.chooseFolder() }
        }
    }

    private var discovery: some View {
        Group {
            Text("Connect to the DJ switch and refresh adapters. Both listening modes are passive.")
                .foregroundStyle(.secondary)
            interfacePicker.disabled(model.busy)
            HStack {
                Button("Scan for 12 seconds") { model.listen(continuous: false) }
                Button("Listen continuously") { model.listen(continuous: true) }.buttonStyle(.borderedProminent)
            }.disabled(model.busy || model.selected == nil)
            Table(model.decks) {
                TableColumn("No.") { deck in Text(String(deck.number)) }.width(38)
                TableColumn("Device") { deck in Text(verbatim: labelText(deck.name, limit: 120)) }
                TableColumn("IPv4", value: \.address)
                TableColumn("MAC", value: \.mac)
            }
            .frame(minHeight: 205)
            .overlay {
                if model.decks.isEmpty {
                    Text("No decks in this list").foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder
    private var inspection: some View {
        Group {
            Text("Inspect a local Device Library without connecting to a deck.").foregroundStyle(.secondary)
            exportPicker
            Toggle("Check analysis files (ANLZ)", isOn: $model.analysis)
            HStack {
                Button("Check export") { model.inspect() }.disabled(model.export == nil)
                    .buttonStyle(.borderedProminent)
                Button("Save JSON report…") { model.save() }.disabled(model.report == nil)
            }
        }.disabled(model.busy)
        if let report = model.report {
            Text(verbatim: report.summary).font(.headline)
            Readout(text: report.details)
        }
    }

    @ViewBuilder
    private var sharing: some View {
        Group {
            Text("Use a dedicated DJ switch. Sharing checks the classic library and adapter again before announcing.")
                .foregroundStyle(.secondary)
            exportPicker
            interfacePicker
            HStack {
                Picker("Player", selection: $model.preferred) {
                    Text("Auto").tag(0)
                    ForEach(1...4, id: \.self) { Text(String($0)).tag($0) }
                }.frame(width: 140)
                Spacer()
                Toggle("CDJ-3000 generation (decks 5–6)", isOn: $model.extended)
            }
            Button("Review sharing…", systemImage: "square.and.arrow.up") { model.confirmShare() }
                .buttonStyle(.borderedProminent).disabled(model.selected == nil || model.export == nil)
        }.disabled(model.busy)
        Text("Stop playback on every deck before stopping sharing. Wait for the eject result before unplugging.")
            .foregroundStyle(.secondary)
        if !model.log.isEmpty { Readout(text: model.log) }
    }

    private var virtual: some View {
        Group {
            Text("Experimental · Local player 2 · 127.0.0.1").font(.headline).foregroundStyle(.secondary)
            GroupBox {
                VStack(alignment: .leading, spacing: 16) {
                    Text("Use EXPORT mode with a disposable library on an isolated network. rekordbox can share across all interfaces. Disconnect LINK manually in rekordbox when finished, even after the simulator stops.")
                    Stepper("Run for \(model.seconds) seconds", value: $model.seconds, in: 5...120, step: 5)
                    Toggle("Request the number of top-level categories", isOn: $model.countCategories)
                    Text("Leave this off to announce only. When enabled, press LINK in rekordbox to request one count.")
                        .foregroundStyle(.secondary)
                    Button("Start Virtual CDJ", systemImage: "play.fill") { model.virtual() }
                        .buttonStyle(.borderedProminent)
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
            }.disabled(model.busy)
            if let server = model.live.server, let count = model.live.categories {
                LabeledContent("Server \(server)", value: "\(count) top-level categories").font(.headline)
            }
        }
    }
}

private struct TestDeckView: View {
    @ObservedObject var model: Session
    var body: some View {
        Group {
            Text("A simulated deck browses over private loopback. No player is announced on Ethernet.")
                .foregroundStyle(.secondary)
            HStack {
                Button("Load demo") { model.useLibrary(nil) }.buttonStyle(.borderedProminent)
                Button("Choose export…") { model.chooseFolder(forTest: true) }
                Text(verbatim: model.demo ? "Built-in demo" : model.library?.path ?? "")
                    .truncationMode(.middle).lineLimit(1).help(model.library?.path ?? "")
            }
            HStack {
                Button("Tracks") { model.browse() }
                Button("Playlists") { model.browse(["--folder", "0"]) }
                TextField("Search by title", text: $model.query).onSubmit { model.search() }
                Button("Search") { model.search() }.disabled(model.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }.disabled(!model.loaded)
            List(selection: $model.row) {
                ForEach(Array(model.tracks.enumerated()), id: \.offset) { index, entry in
                    HStack {
                        Text(verbatim: labelText(entry.title)).lineLimit(1)
                        Spacer()
                        Text(entry.kind.rawValue.capitalized).foregroundStyle(.secondary)
                    }.tag(index)
                }
            }.listStyle(.bordered).frame(minHeight: 190)
            Button(model.selectedEntry?.kind == .track ? "Test track load" : "Open selection") {
                if let selection = model.selectedEntry?.selection { model.browse(selection) }
            }.disabled(model.selectedEntry?.selection == nil)
        }.disabled(model.busy)
        if !model.details.isEmpty { Readout(text: model.details) }
    }
}

private struct Readout: View {
    let text: String
    var body: some View {
        Text(verbatim: text).font(.system(.callout, design: .monospaced))
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(12).background(.background, in: RoundedRectangle(cornerRadius: 8))
    }
}
