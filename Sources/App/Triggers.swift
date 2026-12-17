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

    @concurrent func startTriggerAgent(
        _ topic: String?,
        binary: String,
        profile: AgentProfileOverride?,
        _ listener: any AgentListener
    ) async throws -> AgentSession {
        try core.startAgentWithProfile(topic: topic, binary: binary, profile: profile, listener: listener)
    }

    @concurrent func sendTriggerPrompt(to session: AgentSession, text: String) async throws {
        try session.send(message: text)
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

    private let engine: Engine?
    private var queue: [TriggerMatch] = []
    private var worker: Task<Void, Never>?
    private var notificationDelegate: TriggerNotificationDelegate?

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
        } catch {
            self.error = "\(error)"
        }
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
            triggerId: rule.id,
            triggerName: rule.name,
            pullKey: pull.key,
            pullTopic: "\(pull.repo)#\(pull.number)",
            pullTitle: pull.title,
            pullUrl: pull.url,
            headSha: "",
            reason: "manual",
            action: rule.action,
            notify: rule.notify
        )
        enqueue([match], model: model)
    }

    private func enqueue(_ matches: [TriggerMatch], model: AppModel) {
        queue.append(contentsOf: matches)
        guard worker == nil else { return }
        worker = Task { [weak self, weak model] in
            defer { self?.worker = nil }
            while let self, let model, !self.queue.isEmpty {
                let next = self.queue.removeFirst()
                await self.execute(next, model: model)
            }
        }
    }

    private func execute(_ match: TriggerMatch, model: AppModel) async {
        let logEntry = TriggerRunLog(
            triggerName: match.triggerName,
            pullKey: match.pullKey,
            pullTopic: match.pullTopic,
            pullTitle: match.pullTitle,
            reason: match.reason,
            status: .running,
            summary: "Running…",
            startedAt: .now,
            finishedAt: nil
        )
        runs.insert(logEntry, at: 0)
        if runs.count > 50 { runs.removeLast(runs.count - 50) }

        let (worked, summary) = await runAction(match, model: model)

        if let index = runs.firstIndex(where: { $0.id == logEntry.id }) {
            runs[index].status = worked ? .succeeded : .failed
            runs[index].summary = summary
            runs[index].finishedAt = .now
        }

        if match.notify {
            let title = worked ? "\(match.triggerName) — Ready" : "\(match.triggerName) — Failed"
            let body = "\(match.pullTopic): \(match.pullTitle)\n\(summary)"
            notify(title: title, body: body, pullKey: match.pullKey, model: model)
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
            return await withCheckedContinuation { continuation in
                let listener = TriggerSpecialistsListener { said, worked in
                    continuation.resume(returning: (worked, said))
                }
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
            guard let binary = model.agent.binary, !binary.isEmpty else {
                return (false, "Red Pen’s command-line helper isn’t available.")
            }
            // Resolve prompt command (e.g. "ask.review") to its full prompt text, or use custom text directly.
            let basePrompt = model.agent.prompts.first(where: { $0.command == prompt })?.text ?? prompt
            let promptText: String
            let override: AgentProfileOverride?
            if let profileId,
               let profile = NativeState.shared.stored.agentProfiles.first(where: { $0.id == profileId }) {
                promptText = profile.apply(to: basePrompt)
                override = profile.override
            } else if let agent {
                promptText = basePrompt
                override = AgentProfileOverride(agent: agent, model: modelName, effort: effort)
            } else {
                promptText = basePrompt
                override = nil
            }

            return await withCheckedContinuation { continuation in
                let listener = TriggerAgentListener { said, worked in
                    continuation.resume(returning: (worked, said))
                }
                Task {
                    do {
                        let session = try await engine.startTriggerAgent(
                            match.pullTopic,
                            binary: binary,
                            profile: override,
                            listener
                        )
                        listener.hold(session)
                        try await engine.sendTriggerPrompt(to: session, text: promptText)
                    } catch {
                        listener.finishOnce(said: "\(error)", worked: false)
                    }
                }
            }
        }
    }

    private func notify(title: String, body: String, pullKey: String, model: AppModel) {
        lastNotification = (title: title, body: body, pullKey: pullKey)
        guard !Driver.isDriving else { return }

        let center = UNUserNotificationCenter.current()
        if notificationDelegate == nil {
            let delegate = TriggerNotificationDelegate { [weak model] key in
                Task { @MainActor in
                    guard let model else { return }
                    model.destination = .place(.everything)
                    model.selectedPull = key
                    NSApp.activate(ignoringOtherApps: true)
                }
            }
            notificationDelegate = delegate
            center.delegate = delegate
        }

        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            content.userInfo = ["pullKey": pullKey]
            let request = UNNotificationRequest(
                identifier: "redpen-trigger-\(UUID().uuidString)",
                content: content,
                trigger: nil
            )
            center.add(request)
        }
    }
}

/// Bridges a background agent review to a single completion callback.
private final class TriggerAgentListener: AgentListener, @unchecked Sendable {
    private let lock = NSLock()
    private var finished = false
    private var session: AgentSession?
    private let onDone: @Sendable (String, Bool) -> Void

    init(onDone: @escaping @Sendable (String, Bool) -> Void) {
        self.onDone = onDone
    }

    func hold(_ session: AgentSession) {
        lock.withLock { self.session = session }
    }

    func heard(event: AgentEvent) {
        switch event {
        case .done:
            finishOnce(said: "Review finished; notes and summary are ready.", worked: true)
        case .failed(let why), .ended(let why):
            finishOnce(said: why.isEmpty ? "Agent stopped." : why, worked: false)
        case .text, .thought, .tool, .toolEnded:
            break
        }
    }

    func finishOnce(said: String, worked: Bool) {
        let shouldFire: Bool = lock.withLock {
            guard !finished else { return false }
            finished = true
            session = nil
            return true
        }
        if shouldFire { onDone(said, worked) }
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

    func hold(_ run: SpecialistsRun) {
        lock.withLock { self.run = run }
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

/// Opens the pull request in Red Pen when the user clicks a trigger notification.
private final class TriggerNotificationDelegate: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    private let onOpen: @Sendable (String) -> Void

    init(onOpen: @escaping @Sendable (String) -> Void) {
        self.onOpen = onOpen
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if let key = response.notification.request.content.userInfo["pullKey"] as? String {
            onOpen(key)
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
