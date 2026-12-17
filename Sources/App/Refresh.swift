import SwiftUI

/// Where fetching stands: what the Forges are being asked now, how the last refresh went, and the timer that starts
/// the next one.
@MainActor @Observable
final class FetchState {
    var refreshing = false
    /// The step being taken, as the engine says it.
    var line: String?
    /// Why each Account that didn't answer didn't, from the last refresh. Kept apart from the model's error, which is
    /// the lists' own: an Account offline still leaves what was fetched before to read.
    var problems: [String] = []
    var last: Date?
    @ObservationIgnored var timer: Task<Void, Never>?

    /// A scripted run never asks a Forge, nor do the made-up pull requests: every refresh reads what's kept instead.
    static var allowed: Bool { !Driver.refusesForge && !Examples.running }

    var summary: String {
        if refreshing { return line ?? "Refreshing…" }
        guard let last else { return FetchState.allowed ? "Not yet" : "Off during a scripted run" }
        return last.formatted(date: .omitted, time: .shortened)
    }
}

/// Hears the engine's steps on its own thread and hands them to the main one.
final class ProgressRelay: Progress, Sendable {
    private let hear: @MainActor @Sendable (String) -> Void

    init(_ hear: @escaping @MainActor @Sendable (String) -> Void) {
        self.hear = hear
    }

    func said(line: String) {
        Task { @MainActor in hear(line) }
    }
}

extension Engine {
    @concurrent func refresh(_ progress: ProgressRelay) async throws -> Refreshed {
        try core.refresh(progress: progress)
    }
}

extension AppModel {
    /// Fetches every Account's pull requests, then reads the lists again. During a scripted run it only reads them.
    func refresh() async {
        guard FetchState.allowed, let engine else {
            await reload()
            return
        }
        guard !fetch.refreshing else { return }
        fetch.refreshing = true
        fetch.line = nil
        defer {
            fetch.refreshing = false
            fetch.line = nil
        }
        do {
            let refreshed = try await engine.refresh(ProgressRelay { [weak self] line in self?.fetch.line = line })
            fetch.problems = refreshed.errors
            fetch.last = .now
        } catch {
            fetch.problems = ["\(error)"]
        }
        await reload()
        await triggers.processPending(model: self)
    }

    /// Refreshes now and then every `minutes`, in place of any timer already running.
    func refreshEvery(_ minutes: UInt32) {
        fetch.timer?.cancel()
        guard FetchState.allowed else { return }
        fetch.timer = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refresh()
                try? await Task.sleep(for: .seconds(60 * Double(max(minutes, 1))))
            }
        }
    }

    /// Starts refreshing on the interval in the settings, and again whenever it's changed there.
    func startRefreshing() async {
        await preferences.load()
        if FetchState.allowed {
            await triggers.enable()
        }
        preferences.onIntervalChange = { [weak self] minutes in self?.refreshEvery(minutes) }
        preferences.onAccountAdded = { [weak self] in Task { await self?.refresh() } }
        preferences.onAccountRemoved = { [weak self] in Task { await self?.reload() } }
        refreshEvery(preferences.settings?.refreshMinutes ?? 3)
    }
}

/// The refresh button, and a spinner while it works, in the window's toolbar; an Account that couldn't be reached shows as a
/// warning there, opened for the why, rather than as an alert.
struct FetchStatus: ToolbarContent {
    let model: AppModel
    @State private var showsProblems = false

    var body: some ToolbarContent {
        ToolbarItemGroup(placement: .navigation) {
            // The step being taken is the window's subtitle, where there's room for its words.
            if !model.fetch.refreshing && !model.fetch.problems.isEmpty {
                Button("Couldn’t Refresh", systemImage: "exclamationmark.triangle.fill") { showsProblems.toggle() }
                    .foregroundStyle(.orange)
                    .help("Some Accounts couldn’t be reached")
                    .popover(isPresented: $showsProblems) {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Couldn’t Refresh").font(.headline)
                            ForEach(model.fetch.problems, id: \.self) { problem in
                                Text(problem).textSelection(.enabled)
                            }
                        }
                        .padding()
                        .frame(maxWidth: 360, alignment: .leading)
                    }
            }
            Button {
                Task { await model.refresh() }
            } label: {
                if model.fetch.refreshing {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel("Refreshing")
                } else {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
            }
            .help(model.fetch.refreshing
                ? (model.fetch.line ?? "Refreshing…")
                : (model.fetch.last.map { "Refreshed at \($0.formatted(date: .omitted, time: .shortened))" } ?? "Refresh"))
            .disabled(model.fetch.refreshing)
        }
    }
}
