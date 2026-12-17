import AppKit
import Observation
import SwiftUI

/// What a review by specialists is doing, as its listener hears it on the engine's thread.
enum SpecialistsEvent: Sendable {
    case doing(String)
    case finished(String, worked: Bool)
}

/// Passes a review's events on to the main actor, in order.
final class SpecialistsFeed: SpecialistsListener {
    private let continuation: AsyncStream<SpecialistsEvent>.Continuation
    init(_ continuation: AsyncStream<SpecialistsEvent>.Continuation) { self.continuation = continuation }

    func doing(what: String) { continuation.yield(.doing(what)) }
    func finished(said: String, worked: Bool) {
        continuation.yield(.finished(said, worked: worked))
        continuation.finish()
    }
}

/// What stops a review: the engine's run, or the driver's stand-in.
protocol SpecialistsStopping: AnyObject, Sendable {
    func stop()
}

extension SpecialistsRun: SpecialistsStopping {}

/// Review It with Specialists, run from the app: one at a time, on a thread of the engine's, with Stop. When it's over
/// the notes are read again and what it came to is said in the Agent panel, whose conversation has it.
@MainActor @Observable
final class SpecialistsModel {
    /// The pull request being reviewed, as `owner/repo#12`.
    var topic: String?
    /// What it's doing now.
    var doing: String?
    var stopping = false
    /// What the last one came to.
    var said: (text: String, worked: Bool)?
    /// Its pull request's key, so the changes shown are read again if they're its.
    @ObservationIgnored var key: String?
    @ObservationIgnored private var run: (any SpecialistsStopping)?
    @ObservationIgnored private var listening: Task<Void, Never>?
    /// What starts a review; the driver puts a stand-in here.
    @ObservationIgnored var starter: (@Sendable (String, SpecialistsFeed) async throws -> any SpecialistsStopping)?
    /// Told when one's over, to read the notes and the conversation again.
    @ObservationIgnored var onFinished: (String) -> Void = { _ in }

    private let engine: Engine?

    init(engine: Engine?, binary: String?) {
        self.engine = engine
        if let engine, let binary {
            starter = { key, feed in try await engine.startSpecialists(key, binary: binary, feed) }
        }
        NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.run?.stop() }
        }
    }

    var running: Bool { topic != nil }
    var canStart: Bool { starter != nil && !running }

    /// Starts the specialists on `pull`, or says why they can't.
    func start(_ pull: PullRow) async {
        guard let starter else {
            said = ("No agent can be started: REDPEN_BINARY isn’t set. Run the app with scripts/run.", false)
            return
        }
        if let topic {
            said = ("Specialists are already reviewing \(topic). Stop them first.", false)
            return
        }
        let (stream, continuation) = AsyncStream.makeStream(of: SpecialistsEvent.self)
        let feed = SpecialistsFeed(continuation)
        topic = pull.agentTopic
        key = pull.key
        doing = "Starting…"
        stopping = false
        said = nil
        do {
            run = try await starter(pull.key, feed)
        } catch {
            topic = nil
            doing = nil
            said = ("The specialists couldn’t start: \(describe(error))", false)
            return
        }
        listening = Task { [weak self] in
            for await event in stream { self?.hear(event) }
        }
    }

    func stop() {
        guard running, !stopping else { return }
        stopping = true
        doing = "Stopping…"
        run?.stop()
    }

    func hear(_ event: SpecialistsEvent) {
        switch event {
        case .doing(let what):
            if !stopping { doing = what }
        case .finished(let text, let worked):
            said = (text, worked)
            let key = key
            topic = nil
            doing = nil
            stopping = false
            run = nil
            self.key = nil
            if let key { onFinished(key) }
        }
    }

    // MARK: The driver's

    /// A stand-in where the specialists would start, which does nothing until the driver says it's done.
    func useStandIn() {
        starter = { _, feed in SpecialistsStandIn(feed) }
    }
}

/// The driver's review by specialists: stopping it finishes it as a stopped review does.
final class SpecialistsStandIn: SpecialistsStopping {
    let feed: SpecialistsFeed
    init(_ feed: SpecialistsFeed) { self.feed = feed }
    func stop() {
        feed.finished(said: "The specialists’ review was stopped.", worked: false)
    }
}

/// What can be validated: a note, or the Forge's review comments on a line.
struct ValidateTarget: Hashable, Identifiable {
    let what: ValidateWhatKey
    /// As the picker names it.
    let title: String

    var id: ValidateWhatKey { what }
}

/// A `ValidateWhat` that can be told apart in a picker.
enum ValidateWhatKey: Hashable {
    case note(Int64)
    case comment(path: String, line: UInt32, oldSide: Bool)
}

/// Validate the Comment: the sheet asking which agent, model and effort, and the validators running, each on a thread
/// of the engine's. Several can run at once; each verdict is a note under its comment.
@MainActor @Observable
final class ValidateModel {
    /// The sheet is open.
    var asking = false
    var target: ValidateWhatKey?
    var agent: AgentChoice = .claude
    var chosen = ChosenModel(model: nil, effort: nil)
    /// The validators running, by where their comment is.
    var running: [String] = []
    /// What the last one came to.
    var said: String?
    /// What validates; the driver puts a stand-in here, which answers with `standInAnswer`.
    @ObservationIgnored var validator: (@Sendable (Engine, String, String, ValidateWhat, AgentChoice, ChosenModel)
        async throws -> Validated)?
    @ObservationIgnored var standInAnswer = "Confirmed. The flag is read in two places."
    @ObservationIgnored var onKept: () -> Void = {}

    private let engine: Engine?

    init(engine: Engine?, binary: String?) {
        self.engine = engine
        if let binary {
            validator = { engine, key, patch, what, agent, chosen in
                try await engine.validate(key, patch, what, agent, chosen, binary: binary)
            }
        }
        NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: .main
        ) { _ in stopValidators() }
        // The last choice is kept, as the GPUI app keeps it in its state file; a driven run, the same app as Sam's,
        // neither reads nor keeps it.
        let defaults = UserDefaults.standard
        if !Driver.isDriving, let kept = defaults.string(forKey: "validator.agent"), let agent = AgentChoice(key: kept) {
            self.agent = agent
            chosen = ChosenModel(model: defaults.string(forKey: "validator.model"),
                                 effort: defaults.string(forKey: "validator.effort"))
        }
    }

    var canValidate: Bool { validator != nil }

    /// What can be validated in `changes`: the notes, then the review comments by line, in the current file first.
    static func targets(in changes: Changes, file: String?) -> [ValidateTarget] {
        let notes = changes.notes.filter { $0.kind != .house }.map { note in
            ValidateTarget(what: .note(note.id),
                           title: "Note on \(note.path):\(note.line): \(note.body.prefix(60))")
        }
        var seen = Set<ValidateWhatKey>()
        let comments = changes.comments.sorted { ($0.path == file ? 0 : 1, $0.path) < ($1.path == file ? 0 : 1, $1.path) }
            .compactMap { comment -> ValidateTarget? in
                let key = ValidateWhatKey.comment(path: comment.path, line: comment.line, oldSide: comment.oldSide)
                guard seen.insert(key).inserted else { return nil }
                return ValidateTarget(what: key,
                                      title: "\(comment.author) on \(comment.path):\(comment.line): \(comment.body.prefix(60))")
            }
        return notes + comments
    }

    /// The engine's `ValidateWhat` for `key`, with each review comment said on that line.
    static func what(_ key: ValidateWhatKey, in changes: Changes) -> ValidateWhat {
        switch key {
        case .note(let id):
            return .note(id: id)
        case .comment(let path, let line, let oldSide):
            let said = changes.comments.filter { $0.path == path && $0.line == line && $0.oldSide == oldSide }
                .map { CommentSaid(by: $0.author, body: $0.body) }
            return .comment(path: path, line: line, oldSide: oldSide, said: said)
        }
    }

    /// Opens the sheet on the selected note, or else the first thing that can be validated.
    func ask(in changes: Changes, selected: Int64?, file: String?) {
        let targets = Self.targets(in: changes, file: file)
        target = selected.map { .note($0) }.flatMap { key in targets.contains { $0.what == key } ? key : nil }
            ?? targets.first?.what
        asking = true
    }

    /// Starts validating what the sheet chose, keeping the choice for next time.
    func start(in changes: Changes) {
        guard let engine, let validator, let target, let key = changes.subject.pull else { return }
        asking = false
        if !Driver.isDriving {
            let defaults = UserDefaults.standard
            defaults.set(agent.key, forKey: "validator.agent")
            defaults.set(chosen.model, forKey: "validator.model")
            defaults.set(chosen.effort, forKey: "validator.effort")
        }
        let what = Self.what(target, in: changes)
        let patch = changes.subject.patch
        let (agent, chosen) = (self.agent, self.chosen)
        let place = Self.targets(in: changes, file: nil).first { $0.what == target }?.title ?? "the comment"
        running.append(place)
        said = nil
        Task {
            let by = await engine.validatorName(agent, chosen)
            do {
                let validated = try await validator(engine, key, patch, what, agent, chosen)
                said = switch validated.verdict {
                case let verdict?: "\(validated.by) finds the comment on \(validated.at) \(verdict.lowercased()). "
                    + "Its reasons are in a note under it."
                case nil: "\(validated.by) couldn’t decide about the comment on \(validated.at). "
                    + "What it said is in a note under it."
                }
                onKept()
            } catch {
                said = "\(by) couldn’t validate the comment: \(describe(error))"
            }
            if let at = running.firstIndex(of: place) { running.remove(at: at) }
        }
    }

    // MARK: The driver's

    func useStandIn() {
        validator = { [weak self] engine, key, patch, what, agent, chosen in
            let answer = await MainActor.run { self?.standInAnswer ?? "" }
            let by = await engine.validatorName(agent, chosen)
            return try await engine.keepValidation(key, patch, what, answer, by: by)
        }
    }
}

extension AgentChoice {
    /// As the settings file names it.
    var key: String {
        switch self {
        case .claude: "claude"
        case .pi: "pi"
        case .omp: "omp"
        case .pig: "pig"
        case .acp: "acp"
        }
    }

    init?(key: String) {
        guard let found = [AgentChoice.claude, .pi, .omp, .pig, .acp].first(where: { $0.key == key }) else { return nil }
        self = found
    }
}

extension Engine {
    @concurrent func startSpecialists(_ key: String, binary: String, _ feed: SpecialistsFeed) async throws
        -> any SpecialistsStopping {
        try core.startSpecialists(key: key, binary: binary, listener: feed)
    }

    @concurrent func validate(_ key: String, _ patch: String, _ what: ValidateWhat, _ agent: AgentChoice,
                              _ chosen: ChosenModel, binary: String) async throws -> Validated {
        try core.validateComment(key: key, patch: patch, what: what, agent: agent, chosen: chosen, binary: binary)
    }

    @concurrent func keepValidation(_ key: String, _ patch: String, _ what: ValidateWhat, _ answer: String,
                                    by: String) async throws -> Validated {
        try core.keepValidation(key: key, patch: patch, what: what, answer: answer, by: by)
    }

    @concurrent func validatorName(_ agent: AgentChoice, _ chosen: ChosenModel) async -> String {
        core.validatorName(agent: agent, chosen: chosen)
    }
}

/// Validate the Comment…: which comment, and which agent, model and effort check it.
struct ValidateSheet: View {
    let model: AppModel
    let changes: Changes
    @Bindable var validating: ValidateModel
    let setup: AgentSetupModel

    var body: some View {
        let targets = ValidateModel.targets(in: changes, file: model.reviewing.currentFile)
        VStack(alignment: .leading, spacing: 14) {
            Text("Validate the Comment").font(.headline)
            Text("A second agent checks what the comment says against the code. Its verdict is a note under it, which "
                + "stays in Red Pen unless you promote it.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Form {
                Picker("Comment", selection: $validating.target) {
                    ForEach(targets) { target in
                        Text(target.title).lineLimit(1).tag(Optional(target.what))
                    }
                }
                Picker("Agent", selection: Binding(
                    get: { validating.agent },
                    set: { agent in
                        validating.agent = agent
                        Task { validating.chosen = await setup.chosen(for: agent) }
                    }
                )) {
                    ForEach(model.preferences.agents.filter(\.ready), id: \.choice) { option in
                        Text(option.label).tag(option.choice)
                    }
                }
                switch setup.offers[validating.agent] {
                case nil:
                    LabeledContent("Model and effort") {
                        Text("Asking the agent what it offers…").foregroundStyle(.secondary)
                    }
                case .failure(let why)?:
                    LabeledContent("Model and effort") {
                        Text("Can’t be chosen: \(why.description)").foregroundStyle(.secondary)
                    }
                case .success(let offered)?:
                    ForEach(offered, id: \.id) { setting in
                        OfferedPicker(setting: setting,
                                      value: setting.kind == .model ? validating.chosen.model : validating.chosen.effort) {
                            if setting.kind == .model { validating.chosen.model = $0 } else { validating.chosen.effort = $0 }
                        }
                    }
                }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)
            .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { validating.asking = false }
                    .keyboardShortcut(.cancelAction)
                Button("Validate") { validating.start(in: changes) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(validating.target == nil || !validating.canValidate)
            }
        }
        .padding(20)
        .frame(width: 520)
        .task(id: validating.agent) {
            if model.preferences.agents.isEmpty { await model.preferences.load() }
            await setup.ask(validating.agent)
        }
    }
}
