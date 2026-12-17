import AppKit
import Observation
import UserNotifications

/// Engine calls for Triggers (`ffi/src/triggers.rs`), run off the main thread.
extension Engine {
    @concurrent func enableTriggers() async {
        core.enableTriggers()
    }

    @concurrent func triggersPath() async -> String {
        core.triggersPath()
    }

    @concurrent func triggers() async throws -> [TriggerRule] {
        try core.triggers()
    }

    @concurrent func saveTrigger(_ rule: TriggerRule) async throws -> [TriggerRule] {
        try core.saveTrigger(rule: rule)
    }

    @concurrent func deleteTrigger(_ id: String) async throws -> [TriggerRule] {
        try core.deleteTrigger(id: id)
    }

    @concurrent func previewTrigger(_ query: String) async throws -> UInt32 {
        try core.previewTrigger(query: query)
    }

    @concurrent func takePendingTriggers() async -> [TriggerMatch] {
        core.takePendingTriggers()
    }

    @concurrent func triggerDone(_ id: String) async throws {
        try core.triggerDone(id: id)
    }

    @concurrent func runTriggerScript(triggerName: String, command: String, pullKey: String) async throws -> String {
        try core.runTriggerScript(triggerName: triggerName, command: command, pullKey: pullKey)
    }

    @concurrent func startTriggerSpecialists(
        _ key: String,
        binary: String,
        _ listener: any SpecialistsListener
    ) async throws -> SpecialistsRun {
        try core.startSpecialists(key: key, binary: binary, listener: listener)
    }

    @concurrent func flagPull(_ key: String, mark: String) async throws {
        try core.putMarks(key: key, marks: [mark])
    }
}

/// One execution of a trigger, shown in Settings › Triggers.
struct TriggerRunLog: Identifiable, Equatable {
    enum Status: Equatable {
        case running
        case succeeded
        case failed
    }

    let id = UUID()
    let triggerName: String
    let pullKey: String
    let pullTopic: String
    let pullTitle: String
    let reason: String
    /// Whether it can be stopped: an agent's work can, and a script is stopped when its time is up.
    let stoppable: Bool
    var status: Status
    var summary: String
    let startedAt: Date
    var finishedAt: Date?
}

/// Manages trigger rules, runs matched triggers one at a time in the background, and posts macOS notifications.
@MainActor @Observable
final class TriggerRunner {
    var rules: [TriggerRule] = []
    var path = ""
    var runs: [TriggerRunLog] = []
    var error: String?
    /// Pre-filled name and search query when opening Settings › Triggers from a search or Saved Search.
    var draftName: String?
    var draftQuery: String?
    /// Recorded in drives instead of posting to macOS Notification Center.
    var lastNotification: (title: String, body: String, pullKey: String)?

    /// How long a review's agent may say nothing before it's given up on, and how long specialists, who say less, may
    /// take in all, so one that hangs doesn't hold up the triggers after it.
    @ObservationIgnored var silence = Duration.seconds(10 * 60)
    @ObservationIgnored var specialistsLimit = Duration.seconds(60 * 60)

    var working: Bool { worker != nil }

    private let engine: Engine?
    private var queue: [TriggerMatch] = []
    private var worker: Task<Void, Never>?
    /// Stops what's running now.
    @ObservationIgnored private var stopping: (() -> Void)?

    init(engine: Engine?) {
        self.engine = engine
    }

    func enable() async {
        guard let engine else { return }
        await engine.enableTriggers()
        await load()
    }

    func load() async {
        guard let engine else { return }
        path = await engine.triggersPath()
        do {
            rules = try await engine.triggers()
            error = nil
        } catch {
            self.error = "\(error)"
        }
    }

    func save(_ rule: TriggerRule) async -> Bool {
        guard let engine else { return false }
        do {
            rules = try await engine.saveTrigger(rule)
            error = nil
            forgetUnwanted()
            return true
        } catch {
            self.error = "\(error)"
            return false
        }
    }

    func delete(_ id: String) async {
        guard let engine else { return }
        do {
            rules = try await engine.deleteTrigger(id)
            error = nil
            forgetUnwanted()
        } catch {
            self.error = "\(error)"
        }
    }

    /// Adds a copy of an example, with an id of its own so an earlier copy you've changed is left as it is.
    func add(example: TriggerRule) async {
        var copy = example
        copy.id = UUID().uuidString
        _ = await save(copy)
    }

    /// Runs waiting on a trigger that's since been turned off or deleted don't go ahead; one asked for by hand does.
    private func forgetUnwanted() {
        let on = Set(rules.filter(\.enabled).map(\.id))
        queue.removeAll { !on.contains($0.triggerId) && $0.reason != Self.byHand }
    }

    func preview(_ query: String) async -> UInt32? {
        guard let engine, !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return try? await engine.previewTrigger(query)
    }

    /// Picks up any pull requests matched during the latest refresh and queues them for execution.
    func processPending(model: AppModel) async {
        guard let engine else { return }
        let matches = await engine.takePendingTriggers()
        guard !matches.isEmpty else { return }
        enqueue(matches, model: model)
    }

    /// Runs a trigger immediately against a specific pull request (e.g. from "Run Now" in Settings).
    func runNow(rule: TriggerRule, pull: PullRow, model: AppModel) {
        let match = TriggerMatch(
            id: UUID().uuidString,
            triggerId: rule.id,
            triggerName: rule.name,
            pullKey: pull.key,
            pullTopic: "\(pull.repo)#\(pull.number)",
            pullTitle: pull.title,
            pullUrl: pull.url,
            headSha: "",
            reason: Self.byHand,
            action: rule.action,
            notify: rule.notify
        )
        enqueue([match], model: model)
    }

    private static let byHand = "manual"

    private func enqueue(_ matches: [TriggerMatch], model: AppModel) {
        for match in matches {
            // One still waiting for its turn would only do the same to the same pull request.
            let doubled = queue.filter { $0.triggerId == match.triggerId && $0.pullKey == match.pullKey }
            queue.removeAll { waiting in doubled.contains { $0.id == waiting.id } }
            for each in doubled { Task { await done(each) } }
            queue.append(match)
        }
        guard worker == nil else { return }
        worker = Task { [weak self, weak model] in
            defer { self?.worker = nil }
            while let self, let model, !self.queue.isEmpty {
                guard let next = self.queue.firstIndex(where: { !self.mustWait($0, model) }) else {
                    try? await Task.sleep(for: .seconds(1))
                    continue
                }
                await self.execute(self.queue.remove(at: next), model: model)
            }
        }
    }

    /// Whether the agent is already talking about the pull request in the Agent panel, which a review waits for; the
    /// runs behind it go first.
    private func mustWait(_ match: TriggerMatch, _ model: AppModel) -> Bool {
        if case .review = match.action { model.agent.isBusy(for: match.pullTopic) } else { false }
    }

    /// Takes a run off the list of those to take up again at the next launch.
    private func done(_ match: TriggerMatch) async {
        do {
            try await engine?.triggerDone(match.id)
        } catch {
            AppLog.shared.warning("trigger \(match.triggerName): \(error)")
        }
    }

    /// Stops the agent's work a trigger started, if any is running.
    func stopRunning() { stopping?() }

    private func execute(_ match: TriggerMatch, model: AppModel) async {
        let isScript = if case .script = match.action { true } else { false }
        // Cut short by quitting, a review starts again at the next launch. A script doesn't, since what it did the
        // first time may not bear doing twice.
        if isScript { await done(match) }
        let isFlag = if case .flag = match.action { true } else { false }
        let logEntry = TriggerRunLog(
            triggerName: match.triggerName,
            pullKey: match.pullKey,
            pullTopic: match.pullTopic,
            pullTitle: match.pullTitle,
            reason: match.reason,
            stoppable: !isScript && !isFlag,
            status: .running,
            summary: "Running…",
            startedAt: .now,
            finishedAt: nil
        )
        runs.insert(logEntry, at: 0)
        if runs.count > 50 { runs.removeLast(runs.count - 50) }

        let (worked, summary) = await runAction(match, model: model)
        stopping = nil
        if !isScript { await done(match) }

        if let index = runs.firstIndex(where: { $0.id == logEntry.id }) {
            runs[index].status = worked ? .succeeded : .failed
            runs[index].summary = summary
            runs[index].finishedAt = .now
        }

        if match.notify {
            let title = worked ? "\(match.triggerName) — Ready" : "\(match.triggerName) — Failed"
            let body = "\(match.pullTopic): \(match.pullTitle)\n\(summary)"
            notify(title: title, body: body, match)
        }
    }

    private func runAction(_ match: TriggerMatch, model: AppModel) async -> (Bool, String) {
        guard let engine else { return (false, "Engine is not open.") }
        switch match.action {
        case .script(let command):
            do {
                let output = try await engine.runTriggerScript(
                    triggerName: match.triggerName,
                    command: command,
                    pullKey: match.pullKey
                )
                return (true, output)
            } catch {
                return (false, "\(error)")
            }

        case .flag(let mark):
            do {
                try await engine.flagPull(match.pullKey, mark: mark)
                await model.reload()
                return (true, "Flagged with mark “\(mark)”.")
            } catch {
                return (false, "\(error)")
            }

        case .specialists:
            guard let binary = model.agent.binary, !binary.isEmpty else {
                return (false, "Red Pen’s command-line helper isn’t available.")
            }
            let limit = specialistsLimit
            return await withCheckedContinuation { continuation in
                let listener = TriggerSpecialistsListener { said, worked in
                    continuation.resume(returning: (worked, said))
                }
                stopping = { listener.finishOnce(said: "Stopped.", worked: false) }
                listener.giveUp(after: limit)
                Task {
                    do {
                        // Keep the SpecialistsRun alive until finished.
                        let run = try await engine.startTriggerSpecialists(match.pullKey, binary: binary, listener)
                        listener.hold(run)
                    } catch {
                        listener.finishOnce(said: "\(error)", worked: false)
                    }
                }
            }

        case .review(let prompt, let profileId, let agent, let modelName, let effort):
            // Resolve prompt command (e.g. "ask.review") to its full prompt text, or use custom text directly.
            let text = model.agent.prompts.first(where: { $0.command == prompt })?.text ?? prompt
            var profile = profileId.flatMap { id in
                NativeState.shared.stored.agentProfiles.first { $0.id == id }
            }
            if profile == nil, let agent {
                profile = NativeState.AgentProfile(
                    id: "trigger-\(match.triggerId)", name: match.triggerName, agentRaw: agent.profileRaw,
                    model: modelName, effort: effort)
            }
            let topic = match.pullTopic
            stopping = { [weak model] in Task { await model?.agent.stop(topic) } }
            let (worked, said) = await model.agent.answer(text, topic: topic, profile: profile, silence: silence)
            return (worked, worked ? "Review finished; notes and summary are ready." : said)
        }
    }

    private func notify(title: String, body: String, _ match: TriggerMatch) {
        lastNotification = (title: title, body: body, pullKey: match.pullKey)
        guard !Driver.isDriving else { return }

        let center = UNUserNotificationCenter.current()
        let url = match.pullUrl
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            content.userInfo = [TriggerNotifications.pullUrl: url]
            let request = UNNotificationRequest(
                identifier: "redpen-trigger-\(UUID().uuidString)",
                content: content,
                trigger: nil
            )
            center.add(request)
        }
    }
}

/// Bridges a background specialists review to a single completion callback.
private final class TriggerSpecialistsListener: SpecialistsListener, @unchecked Sendable {
    private let lock = NSLock()
    private var finished = false
    private var run: SpecialistsRun?
    private let onDone: @Sendable (String, Bool) -> Void

    init(onDone: @escaping @Sendable (String, Bool) -> Void) {
        self.onDone = onDone
    }

    /// Keeps the run going until it's over. One already given up on is let go, which stops it.
    func hold(_ run: SpecialistsRun) {
        lock.withLock { if !finished { self.run = run } }
    }

    func giveUp(after limit: Duration) {
        Task { [weak self] in
            try? await Task.sleep(for: limit)
            self?.finishOnce(
                said: "Stopped: the specialists took longer than \(limit.formatted(.units(width: .wide))).", worked: false)
        }
    }

    func doing(what: String) {}

    func finished(said: String, worked: Bool) {
        finishOnce(said: said, worked: worked)
    }

    func finishOnce(said: String, worked: Bool) {
        let shouldFire: Bool = lock.withLock {
            guard !finished else { return false }
            finished = true
            run = nil
            return true
        }
        if shouldFire { onDone(said, worked) }
    }
}

/// Opens the pull request a clicked notification is about. It's put in place as the app launches, since a click on a
/// notification from an earlier run is what may have launched it, and macOS says so only then.
final class TriggerNotifications: NSObject, UNUserNotificationCenterDelegate, Sendable {
    static let pullUrl = "pullUrl"
    private static let shared = TriggerNotifications()

    static func launching() {
        guard !Driver.isDriving, !Examples.running else { return }
        UNUserNotificationCenter.current().delegate = shared
    }

    /// The link that opens the pull request at `address`, which waits for the window's model as any link does.
    static func link(to address: String) -> URL? {
        address.addingPercentEncoding(withAllowedCharacters: .alphanumerics)
            .flatMap { URL(string: "redpen-native:pull/\($0)") }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let address = response.notification.request.content.userInfo[Self.pullUrl] as? String
        if let link = address.flatMap(Self.link) {
            Task { @MainActor in Around.open([link]) }
        }
        completionHandler()
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound])
    }
}
