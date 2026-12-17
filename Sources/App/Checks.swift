import SwiftUI

/// The checks on the pull request shown, as its Forge last said them, and the logs read so far.
struct ChecksState {
    /// The pull request they're of.
    var key: String?
    var rows: [CheckRow] = []
    var loading = false
    var error: String?
    /// The check selected, by its place in `rows`, since two may share a name.
    var selected: Int?
    /// Each check's log once read, by its place in `rows`.
    var logs: [Int: String] = [:]
    var readingLog = false
    var logError: String?
    /// Files a driven run is given in place of the Forge: checks as JSON, and a log.
    var fixture: String?
    var logFixture: String?

    var selectedRow: CheckRow? {
        selected.flatMap { rows.indices.contains($0) ? rows[$0] : nil }
    }
}

extension CheckState {
    var symbol: String {
        switch self {
        case .failing: "xmark.circle.fill"
        case .pending: "clock.fill"
        case .passing: "checkmark.circle.fill"
        case .none: "minus.circle"
        }
    }

    var color: Color {
        switch self {
        case .failing: .red
        case .pending: .orange
        case .passing: .green
        case .none: .secondary
        }
    }

    var title: String {
        switch self {
        case .failing: "Failing"
        case .pending: "Running"
        case .passing: "Passed"
        case .none: "No state"
        }
    }
}

/// A check as a fixture file writes it, for a driven run.
private struct CheckFixture: Decodable {
    var name: String
    var state: String
    var said: String
    var url: String?
    var output: String
    var job: UInt64?

    var row: CheckRow {
        let state: CheckState = switch self.state {
        case "failing": .failing
        case "pending": .pending
        case "passing": .passing
        default: .none
        }
        return CheckRow(name: name, state: state, said: said, url: url, output: output, job: job)
    }
}

extension AppModel {
    /// Asks the Forge for the checks on `pull`'s head, or reads them from the fixture a driven run was given. A
    /// driven run never asks the Forge.
    func loadChecks(_ pull: PullRow) async {
        let fresh = checks.key != pull.key
        checks.key = pull.key
        if fresh {
            checks.rows = []
            checks.selected = nil
            checks.logs = [:]
        }
        checks.loading = true
        checks.error = nil
        checks.logError = nil
        defer { checks.loading = false }
        do {
            let rows: [CheckRow]
            if let file = checks.fixture {
                let data = try Data(contentsOf: URL(filePath: file))
                rows = try JSONDecoder().decode([CheckFixture].self, from: data).map(\.row)
            } else if Driver.refusesForge {
                throw ReviewError("A driven run never asks the Forge: give it checks with checks-fixture first.")
            } else if let engine {
                rows = try await engine.checks(pull.key)
            } else {
                return
            }
            guard checks.key == pull.key else { return }
            checks.rows = rows
            checks.logs = [:]
            if checks.selected.map({ !rows.indices.contains($0) }) ?? true { checks.selected = rows.isEmpty ? nil : 0 }
        } catch {
            checks.error = said(error)
        }
    }

    /// Reads the selected check's log, its errors and end: from its Forge, or a driven run's fixture.
    func readLog() async {
        guard let at = checks.selected, let row = checks.selectedRow, let key = checks.key, !checks.readingLog
        else { return }
        checks.readingLog = true
        checks.logError = nil
        defer { checks.readingLog = false }
        do {
            let log: String
            if let file = checks.logFixture {
                log = try String(contentsOfFile: file, encoding: .utf8)
            } else if Driver.refusesForge {
                throw ReviewError("A driven run never asks the Forge: give it a log with checks-log-fixture first.")
            } else if let engine {
                log = try await engine.checkLog(key, row)
            } else {
                return
            }
            guard checks.key == key else { return }
            checks.logs[at] = log
        } catch {
            checks.logError = said(error)
        }
    }
}

extension Engine {
    /// Reads from the Forge; only `AppModel.loadChecks` calls it, and never in a driven run.
    @concurrent fileprivate func checks(_ key: String) async throws -> [CheckRow] {
        try core.fetchChecks(key: key)
    }

    /// Reads from the Forge; only `AppModel.readLog` calls it, and never in a driven run.
    @concurrent fileprivate func checkLog(_ key: String, _ row: CheckRow) async throws -> String {
        try core.checkLog(key: key, name: row.name, job: row.job)
    }
}

/// The checks on a pull request's head commit, failing ones first, and the one selected with its log.
struct ChecksView: View {
    @Bindable var model: AppModel
    let pull: PullRow

    var body: some View {
        let state = model.checks
        Group {
            if state.key == pull.key, !state.rows.isEmpty {
                // One above the other, since a log's lines are long and the column is narrow.
                VSplitView {
                    List(selection: $model.checks.selected) {
                        ForEach(Array(state.rows.enumerated()), id: \.offset) { at, row in
                            CheckLine(row: row).tag(at)
                        }
                    }
                    .listStyle(.inset)
                    .frame(minHeight: 120, idealHeight: 240)
                    CheckDetail(model: model)
                        .frame(maxWidth: .infinity, minHeight: 220, maxHeight: .infinity)
                }
            } else if state.loading {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let error = state.error {
                ContentUnavailableView("Couldn’t Read the Checks", systemImage: "exclamationmark.triangle",
                                       description: Text(error))
            } else {
                ContentUnavailableView("No Checks", systemImage: "checkmark.seal",
                                       description: Text("Nothing has checked this pull request’s head commit."))
            }
        }
        .task(id: ChecksLoad(key: pull.key, fixture: state.fixture)) {
            guard model.checks.key != pull.key || state.fixture != nil else { return }
            await model.loadChecks(pull)
        }
    }
}

private struct ChecksLoad: Hashable {
    let key: String
    let fixture: String?
}

private struct CheckLine: View {
    let row: CheckRow

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: row.state.symbol).foregroundStyle(row.state.color)
                .accessibilityLabel(row.state.title)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name).lineLimit(1)
                Text(row.said.replacingOccurrences(of: "_", with: " "))
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 2)
    }
}

/// The selected check: what it wrote of itself, where it's seen, and its log once read.
private struct CheckDetail: View {
    @Bindable var model: AppModel
    @Environment(\.openURL) private var openURL

    var body: some View {
        let state = model.checks
        if let row = state.selectedRow {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: row.state.symbol).foregroundStyle(row.state.color)
                    Text(row.name).font(.headline)
                    Text("\(row.state.title) · \(row.said.replacingOccurrences(of: "_", with: " "))")
                        .font(.callout).foregroundStyle(.secondary)
                    Spacer()
                }
                HStack(spacing: 8) {
                    if let url = row.url.flatMap(URL.init(string:)) {
                        Button("Open in Browser", systemImage: "safari") { openURL(url) }
                    }
                    if row.job != nil {
                        Button(state.readingLog ? "Reading…" : "Read Log", systemImage: "doc.text") {
                            Task { await model.readLog() }
                        }
                        .disabled(state.readingLog || state.selected.map { state.logs[$0] != nil } == true)
                    }
                }
                .controlSize(.small)
                if !row.output.isEmpty {
                    Text(row.output).font(.callout).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let error = state.logError {
                    Text(error).font(.callout).foregroundStyle(.red)
                }
                if let log = state.selected.flatMap({ state.logs[$0] }) {
                    ScrollView([.vertical, .horizontal]) {
                        Text(log).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                    }
                    .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                } else if row.job == nil {
                    Text(row.url == nil
                        ? "Its Forge keeps no log for this check."
                        : "Its Forge keeps no log for this check; it can be seen in the browser.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            .padding(16)
            .background(Color(nsColor: .textBackgroundColor))
        } else {
            ContentUnavailableView("No Check Selected", systemImage: "checklist")
        }
    }
}
