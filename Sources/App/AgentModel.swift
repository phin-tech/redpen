import AppKit
import Observation

/// One thing said in a conversation with the agent, as the panel shows it.
enum AgentSaid: Equatable {
    case you(String)
    case agent(String)
    /// Its thinking before it answers, folded away; the engine doesn't keep it.
    case thought(String)
    case tool(id: String, name: String, label: String, progress: ToolProgress)
    case failed(String)
}

enum ToolProgress: Equatable {
    case running, done, failed
}

/// What a running agent is told: the engine's session, or the driver's stand-in. Both block, writing to a pipe, so
/// they're called off the main thread.
protocol AgentTalk: AnyObject, Sendable {
    func send(_ message: String) throws
    /// Whether it could stop answering without ending.
    func stop() -> Bool
}

/// The engine's session, which ends the agent's process when it's let go.
final class LiveTalk: AgentTalk {
    let session: AgentSession
    init(_ session: AgentSession) { self.session = session }
    func send(_ message: String) throws { try session.send(message: message) }
    func stop() -> Bool { session.stop() }
}

/// Hears the agent on the engine's thread and passes each event on, in order, to the main actor's loop reading the
/// stream: the continuation is the only thing touched from that thread, and it's safe to yield to from any.
final class AgentFeed: AgentListener {
    private let continuation: AsyncStream<AgentEvent>.Continuation

    init(_ continuation: AsyncStream<AgentEvent>.Continuation) { self.continuation = continuation }

    func heard(event: AgentEvent) {
        continuation.yield(event)
        // The engine says nothing after its process has ended.
        if case .ended = event { continuation.finish() }
    }
}

/// A conversation about one topic, with the agent talking in it if one's been started.
@MainActor @Observable
final class AgentThread {
    let topic: String?
    var said: [AgentSaid] = []
    /// Waiting for the agent to finish answering.
    var busy = false
    var stopping = false
    /// Sent while it was answering, each said in turn once it's done.
    var waiting: [String] = []
    /// What's being written in the composer, kept per conversation.
    var draft = ""
    /// Counts what's been heard, so the panel follows an answer as it grows.
    var revision = 0
    @ObservationIgnored var talk: (any AgentTalk)?
    @ObservationIgnored var feed: AgentFeed?
    @ObservationIgnored var listening: Task<Void, Never>?
    @ObservationIgnored var used = 0
    /// Stopped short, it'll still say it's done with the answer it was giving, which is let pass.
    @ObservationIgnored var hushed = false
    /// When its file was last read, to read it again when something else adds to it (`AgentExtras.swift`).
    @ObservationIgnored var stamp: Int64 = 0
    /// Which named profile the running session was started with (nil = main agent from settings).
    @ObservationIgnored var activeProfileId: String?
    /// Told once when the answer being given is over, and whether it worked (`AgentModel.answer`).
    @ObservationIgnored var whenAnswered: ((Bool, String) -> Void)?

    init(topic: String?) { self.topic = topic }

    var running: Bool { talk != nil }
}

/// The Agent panel's state: a conversation per topic (`owner/repo#12`, or none for all pull requests), each agent
/// started on the first message and kept while it's one of the few talked to lately.
@MainActor @Observable
final class AgentModel {
    var shown = false
    /// The panel talks about all pull requests rather than the selected one.
    var aboutAll = false
    var prompts: [AgentPrompt] = []
    var agentName = "Agent"
    /// Bumped to put the keys in the composer.
    var focusRequests = 0
    /// Bumped whenever any thread starts, updates, or finishes so toolbar/diff live status indicators redraw immediately.
    var activityRevision = 0
    /// Not watched: each conversation is, and a view asking for one that isn't there yet makes it as it draws.
    @ObservationIgnored private(set) var threads: [String?: AgentThread] = [:]

    /// Red Pen's binary, which serves the agent its tools; without it nothing is started.
    let binary = AgentModel.redpenBinary
    /// `REDPEN_BINARY` names one (`scripts/run` builds `../redpen`'s); otherwise the bundled helper in this app,
    /// the installed `redpen` command, or the GPUI app's own binary.
    static let redpenBinary: String? = {
        if let named = ProcessInfo.processInfo.environment["REDPEN_BINARY"] { return named.isEmpty ? nil : named }
        guard !Driver.isDriving else { return nil }
        let bundled = Bundle.main.bundleURL.appending(path: "Contents/Helpers/redpen").path(percentEncoded: false)
        let home = FileManager.default.homeDirectoryForCurrentUser.path(percentEncoded: false)
        return [bundled, "\(home).local/bin/redpen", "/Applications/Red Pen.app/Contents/MacOS/Red Pen"]
            .first { FileManager.default.isExecutableFile(atPath: $0) }
    }()
    /// Settings › Agent and Apps, the specialists, the validators and the tour's threads (`AgentSetup.swift`,
    /// `AgentReviews.swift`, `TourThreads.swift`).
    let setup: AgentSetupModel
    let specialists: SpecialistsModel
    let validating: ValidateModel
    let tourThread: TourThreadModel
    /// What starts an agent on a topic; the driver puts a stand-in here to check the panel with no agent.
    var starter: (@Sendable (String?, AgentFeed) async throws -> any AgentTalk)?
    var profileStarter: (@Sendable (String?, AgentProfileOverride?, AgentFeed) async throws -> any AgentTalk)?
    /// How many agents are kept running at once; the least recently talked to of the idle ones ends first.
    private let kept = 3
    private var uses = 0
    let engine: Engine?

    init(engine: Engine?) {
        self.engine = engine
        setup = AgentSetupModel(engine: engine)
        specialists = SpecialistsModel(engine: engine, binary: Self.redpenBinary)
        validating = ValidateModel(engine: engine, binary: Self.redpenBinary)
        tourThread = TourThreadModel(engine: engine)
        if let engine, let binary {
            starter = { topic, feed in try await engine.startAgent(topic, binary: binary, feed) }
            profileStarter = { topic, profile, feed in
                try await engine.startAgent(topic, binary: binary, profile: profile, feed)
            }
        }
        guard let engine else { return }
        // Read now, not later, since the menus are made once and don't follow the model: a settings file, read fast.
        prompts = engine.core.prompts()
        agentName = engine.core.agentName()
        NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.endAll() }
        }
    }

    var canStart: Bool { starter != nil }

    /// Whether the agent has an active turn running on `topic` (observed cleanly without creating a thread).
    func isBusy(for topic: String?) -> Bool {
        _ = activityRevision
        return threads[topic]?.busy == true
    }

    /// Concise live status text for the diff/toolbar activity indicator while the agent is working on `topic`.
    func liveStatus(for topic: String?) -> String? {
        _ = activityRevision
        if let spec = specialists.topic, spec == topic {
            return specialists.doing.map { "Specialists: \($0)" } ?? "Specialists are reviewing…"
        }
        if let place = validating.running.first {
            return "Validating \(place)…"
        }
        guard let thread = threads[topic], thread.busy else { return nil }
        if thread.stopping { return "Stopping \(agentName)…" }
        switch thread.said.last {
        case .tool(_, let name, _, .running):
            let short = name.split(separator: "__").last.map(String.init) ?? name
            return "\(agentName) is using \(short)…"
        case .agent:
            return "\(agentName) is writing…"
        default:
            return "\(agentName) is thinking…"
        }
    }

    /// The conversation about `topic`, read from where it's kept the first time it's asked for.
    func thread(_ topic: String?) -> AgentThread {
        if let thread = threads[topic] { return thread }
        let thread = AgentThread(topic: topic)
        threads[topic] = thread
        if let engine {
            Task {
                thread.stamp = await engine.transcriptStamp(topic)
                let kept = await engine.agentTranscript(topic)
                // Anything heard while it was read goes after it.
                thread.said = kept + thread.said
                thread.revision += 1
            }
        }
        return thread
    }

    /// Sends `text` in the conversation about `topic`, starting its agent if it hasn't been. While it's answering, the
    /// message waits its turn.
    func send(_ text: String, topic: String?, profile: NativeState.AgentProfile? = nil) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, canStart else { return }
        let thread = thread(topic)
        uses += 1
        thread.used = uses
        if thread.busy {
            thread.waiting.append(text)
            return
        }
        if thread.talk != nil && thread.activeProfileId != profile?.id {
            end(thread)
        }
        thread.activeProfileId = profile?.id
        let outbound = profile?.apply(to: text) ?? text
        thread.said.append(.you(text))
        thread.busy = true
        thread.stopping = false
        thread.revision += 1
        activityRevision += 1
        Task { await deliver(outbound, in: thread, profile: profile?.override) }
    }

    /// Sends `text` as `send` does and waits for the answer to be over: whether it worked, and if not, why. It goes
    /// through the panel's own conversation, so one agent at a time talks in it and the panel shows and stops it. One
    /// that says nothing for `silence` is given up on and ended.
    func answer(
        _ text: String, topic: String, profile: NativeState.AgentProfile?, silence: Duration
    ) async -> (worked: Bool, said: String) {
        guard canStart else { return (false, "Red Pen’s command-line helper isn’t available.") }
        let thread = thread(topic)
        guard !thread.busy else { return (false, "The agent is already busy on \(topic).") }
        let watch = Task { [weak self] in
            var heard = -1
            while heard != thread.revision {
                heard = thread.revision
                try await Task.sleep(for: silence)
            }
            await self?.giveUp(on: thread, after: silence)
        }
        defer { watch.cancel() }
        return await withCheckedContinuation { continuation in
            thread.whenAnswered = { continuation.resume(returning: ($0, $1)) }
            send(text, topic: topic, profile: profile)
        }
    }

    private func giveUp(on thread: AgentThread, after silence: Duration) async {
        guard thread.whenAnswered != nil else { return }
        answered(thread, false, "Stopped: the agent said nothing for \(silence.formatted(.units(width: .wide))).")
        await stop(thread.topic)
        // Its process may be stuck, so the next message starts another.
        if !thread.busy { end(thread) }
    }

    private func answered(_ thread: AgentThread, _ worked: Bool, _ said: String) {
        guard let tell = thread.whenAnswered else { return }
        thread.whenAnswered = nil
        tell(worked, said)
    }

    private func deliver(_ text: String, in thread: AgentThread, profile: AgentProfileOverride? = nil) async {
        do {
            if thread.talk == nil {
                try await start(thread, profile: profile)
            }
            guard let talk = thread.talk else { return }
            try await Self.say(text, to: talk)
        } catch {
            thread.said.append(.failed("\(error)"))
            answered(thread, false, "\(error)")
            thread.busy = false
            thread.revision += 1
            activityRevision += 1
        }
    }

    private func start(_ thread: AgentThread, profile: AgentProfileOverride? = nil) async throws {
        guard starter != nil || profileStarter != nil else { return }
        endIdle(keeping: kept - 1, besides: thread)
        let feed = listen(thread)
        if let profile, let profileStarter {
            thread.talk = try await profileStarter(thread.topic, profile, feed)
        } else if let starter {
            thread.talk = try await starter(thread.topic, feed)
        }
    }

    /// Opens the stream the agent's events reach `thread` through, read on the main actor until it ends.
    private func listen(_ thread: AgentThread) -> AgentFeed {
        if let feed = thread.feed { return feed }
        let (stream, continuation) = AsyncStream.makeStream(of: AgentEvent.self)
        let feed = AgentFeed(continuation)
        thread.feed = feed
        thread.listening = Task { [weak self, weak thread] in
            for await event in stream {
                guard let self, let thread else { return }
                self.hear(event, in: thread)
            }
        }
        return feed
    }

    @concurrent private static func say(_ text: String, to talk: any AgentTalk) async throws {
        try talk.send(text)
    }

    @concurrent private static func stop(_ talk: any AgentTalk) async -> Bool {
        talk.stop()
    }

    private func hear(_ event: AgentEvent, in thread: AgentThread) {
        thread.revision += 1
        switch event {
        case .text(let text):
            thread.busy = true
            if case .agent(let before) = thread.said.last {
                thread.said[thread.said.count - 1] = .agent(before + text)
            } else {
                thread.said.append(.agent(text))
            }
        case .thought(let text):
            thread.busy = true
            if case .thought(let before) = thread.said.last {
                thread.said[thread.said.count - 1] = .thought(before + text)
            } else {
                thread.said.append(.thought(text))
            }
        case .tool(let id, let name, let label):
            thread.busy = true
            thread.said.append(.tool(id: id, name: name, label: label, progress: .running))
        case .toolEnded(let id, let failed):
            if let at = thread.said.lastIndex(where: {
                if case .tool(id, _, _, .running) = $0 { true } else { false }
            }), case .tool(_, let name, let label, _) = thread.said[at] {
                thread.said[at] = .tool(id: id, name: name, label: label, progress: failed ? .failed : .done)
            }
        case .done:
            if !thread.hushed { answered(thread, true, "") }
            finished(thread)
        case .failed(let why):
            // An answer stopped short ends as the agent says, which isn't news.
            if !thread.hushed {
                thread.said.append(.failed(why))
                answered(thread, false, why)
            }
            finished(thread)
        case .ended(let why):
            answered(thread, false, why.isEmpty ? "The agent ended." : why)
            if !thread.stopping {
                thread.said.append(.failed(why.isEmpty ? "The agent ended." : "The agent ended: \(why)"))
            }
            end(thread)
        }
    }

    /// The agent has answered: tools it didn't say it finished are done, and the next waiting message is sent.
    private func finished(_ thread: AgentThread) {
        thread.said = thread.said.map {
            if case .tool(let id, let name, let label, .running) = $0 {
                .tool(id: id, name: name, label: label, progress: .done)
            } else { $0 }
        }
        thread.busy = false
        thread.stopping = false
        activityRevision += 1
        if thread.hushed {
            // The end of an answer stopped short: the conversation was freed when it was stopped.
            thread.hushed = false
        } else if !thread.waiting.isEmpty {
            send(thread.waiting.removeFirst(), topic: thread.topic)
        }
    }

    /// Stops the agent answering about `topic`, as the GPUI panel does: one that can't stop short (Claude Code) is
    /// ended, and its conversation resumed at the next message. Either way the conversation is free at once, and what
    /// was waiting goes back to the composer rather than off to the agent.
    func stop(_ topic: String?) async {
        guard let thread = threads[topic], thread.busy, !thread.stopping else { return }
        thread.stopping = true
        thread.revision += 1
        activityRevision += 1
        var stoppedShort = false
        if let talk = thread.talk { stoppedShort = await Self.stop(talk) }
        // It may have finished on its own meanwhile.
        guard thread.stopping else { return }
        answered(thread, false, "Stopped.")
        if stoppedShort {
            thread.hushed = true
        } else {
            end(thread)
        }
        thread.said.append(.failed("Stopped."))
        thread.said = thread.said.map {
            if case .tool(let id, let name, let label, .running) = $0 {
                .tool(id: id, name: name, label: label, progress: .failed)
            } else { $0 }
        }
        thread.busy = false
        thread.stopping = false
        activityRevision += 1
        if !thread.waiting.isEmpty {
            thread.draft = (thread.waiting + [thread.draft].filter { !$0.isEmpty }).joined(separator: "\n\n")
            thread.waiting = []
        }
    }

    /// Ends `thread`'s agent: letting go of its session ends its process, and what it says while ending isn't heard.
    private func end(_ thread: AgentThread) {
        answered(thread, false, "The agent was ended.")
        thread.listening?.cancel()
        thread.listening = nil
        thread.feed = nil
        thread.talk = nil
        thread.busy = false
        thread.stopping = false
        thread.hushed = false
    }

    /// Ends the least recently used idle agents until at most `count` others besides `thread` are running.
    private func endIdle(keeping count: Int, besides thread: AgentThread) {
        let idle = threads.values
            .filter { $0 !== thread && $0.running && !$0.busy }
            .sorted { $0.used < $1.used }
        let running = threads.values.filter { $0 !== thread && $0.running }.count
        for each in idle.prefix(max(0, running - count)) { end(each) }
    }

    func endAll() {
        threads.values.forEach(end)
    }

    /// Sends a prompt in the conversation it's about: the selected pull request's, or all of them.
    func ask(_ prompt: AgentPrompt, pull: PullRow?) {
        let topic: String?
        switch prompt.scope {
        case .queue:
            topic = nil
            aboutAll = true
        case .pull:
            guard let pull else { return }
            topic = pull.agentTopic
            aboutAll = false
        }
        shown = true
        let profile = NativeState.shared.profile(for: prompt.command)
        send(prompt.text, topic: topic, profile: profile)
    }

    func focusComposer() {
        shown = true
        focusRequests += 1
    }

    // MARK: The driver's

    /// What the stand-in agent was sent, for the driver to check.
    @ObservationIgnored var standInSent: [String] = []

    /// Puts a stand-in where the agent would start, which hears what it's sent and says nothing: the driver says it
    /// with `inject`. `stopsShort` stops as a Pi does; otherwise Stop ends it, as Claude Code is.
    func useStandIn(stopsShort: Bool) {
        starter = { [weak self] _, _ in
            StandIn(stopsShort: stopsShort) { message in Task { @MainActor in self?.standInHeard(message) } }
        }
    }

    /// Passes `event` to the conversation about `topic` as the agent's feed would, through the same stream.
    func inject(_ event: AgentEvent, topic: String?) {
        listen(thread(topic)).heard(event: event)
    }

    fileprivate func standInHeard(_ message: String) {
        standInSent.append(message)
    }
}

/// The driver's agent, which only remembers what it was sent.
private final class StandIn: AgentTalk {
    private let stopsShort: Bool
    private let heard: @Sendable (String) -> Void
    init(stopsShort: Bool, heard: @escaping @Sendable (String) -> Void) {
        self.stopsShort = stopsShort
        self.heard = heard
    }
    func send(_ message: String) throws { heard(message) }
    func stop() -> Bool { stopsShort }
}

extension PullRow {
    /// The conversation about this pull request, named as Red Pen names it.
    var agentTopic: String { "\(repo)#\(number)" }
}

extension AppModel {
    /// The conversation the Agent panel shows: the selected pull request's, or with none selected or all asked for,
    /// the one about them all.
    var agentTopic: String? {
        agent.aboutAll ? nil : pull?.agentTopic
    }
}

extension Engine {
    @concurrent func startAgent(_ topic: String?, binary: String, _ feed: AgentFeed) async throws -> any AgentTalk {
        LiveTalk(try core.startAgent(topic: topic, binary: binary, listener: feed))
    }

    @concurrent func startAgent(
        _ topic: String?, binary: String, profile: AgentProfileOverride?, _ feed: AgentFeed
    ) async throws -> any AgentTalk {
        LiveTalk(try core.startAgentWithProfile(topic: topic, binary: binary, profile: profile, listener: feed))
    }

    @concurrent func agentTranscript(_ topic: String?) async -> [AgentSaid] {
        let lines = (try? core.agentTranscript(topic: topic)) ?? []
        return lines.map { line in
            switch line {
            case .you(let text): .you(text)
            case .agent(let text): .agent(text)
            case .tool(let label): .tool(id: "", name: "", label: label, progress: .done)
            case .failed(let why): .failed(why)
            }
        }
    }
}
