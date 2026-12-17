import AppKit
import Observation

/// What the sidebar can show: a Place over the lists, a branch's Local Changes, or a Plan Review.
enum Destination: Hashable {
    case place(Place)
    case local(String)
    case plan(String)
    /// A Saved Search, by its name.
    case search(String)
}

enum Place: String, CaseIterable {
    case everything, review, team, yours, following, picked

    var title: String {
        switch self {
        case .everything: "Everything"
        case .review: "Review Queue"
        case .team: "Team Requests"
        case .yours: "Your Pulls"
        case .following: "Following"
        case .picked: "Picked"
        }
    }

    var symbol: String {
        switch self {
        case .everything: "tray.full"
        case .review: "eye"
        case .team: "person.2"
        case .yours: "arrow.triangle.pull"
        case .following: "star"
        case .picked: "bookmark"
        }
    }

    func holds(_ kind: SectionKind) -> Bool {
        switch self {
        case .everything: true
        case .review: kind == .review
        case .team: kind == .team
        case .yours: kind == .yourMove || kind == .waiting || kind == .drafts
        case .following: kind == .following
        case .picked: kind == .picked
        }
    }
}

/// A line of the diff to go to.
struct LinePlace: Equatable {
    var path: String
    var line: UInt32
    var oldSide: Bool
}

/// A branch's or a pull request's changes, read and parsed once, with its notes.
struct Changes {
    var subject: Subject
    var files: [DiffFile]
    var notes: [DiffNote]
    /// The Forge's review comments on lines, for a pull request.
    var comments: [ForgeComment]
    /// Files marked Viewed whose changes are as they were then.
    var viewed: Set<String>
    var tour: TourView?
    /// House note files on the lines they're about (`NotesFinished.swift`).
    var house: [HouseFile] = []
    /// Whole files, and what's new since the last look (`DiffLook.swift`).
    var look = ChangesLook()
    /// Counts loads, so the diff knows when its rows are new.
    var version: Int
}

@MainActor @Observable
final class AppModel {
    var sections: [QueueSection] = []
    var destination: Destination? = .place(.everything)
    var selectedPull: String?
    var search = ""
    /// Set by Find (⌘F) to put the focus in the search field.
    var searchFocused = false
    var folders: [String] = []
    var changes: Changes?
    var jumpToFile: String?
    var jumpToLine: LinePlace?
    var showsTour = true
    var inspectorTab: InspectorTab = .agent
    var leftRailTab: LeftRailTab = .queue
    var reviewing = Reviewing()
    var forge = ForgeActing()
    /// Review a Pull Request… (`Picks.swift`).
    var picks = PickState()
    var checks = ChecksState()
    var error: String?
    var loading = false
    /// Whether the lists have been read once.
    var loaded = false
    /// The window's, for Undo Snooze and Undo Dismiss; the view hands it over.
    @ObservationIgnored var undoManager: UndoManager?

    let engine: Engine?
    /// Fetching from the Forges, and the timer that does it (`Refresh.swift`).
    let fetch = FetchState()
    /// The Settings window's (`SettingsWindow.swift`).
    let preferences: Preferences
    @ObservationIgnored var loads = 0
    let agent: AgentModel
    /// The filter, the Saved Searches and the sheets asking for a time (`Lists.swift`).
    let lists = ListsModel()
    /// The command palette, ⌘K (`Commands/Palette.swift`).
    let palette = PaletteModel()
    /// How the diff is shown, and the moves the menus ask of it (`DiffCommands.swift`).
    let diff = DiffState()
    /// Marks, stacks, following and refreshing one (`Triage.swift`).
    let triage = TriageState()
    /// Replies, edits, suggestions, Answers, House note files and how notes are set (`NotesFinished.swift`).
    let noting = Noting()
    /// The app around the window: links, the shortcut, Open With, the command line (`AppAround.swift`).
    let around: Around
    /// Rounds of feedback on Local Changes (`Rounds.swift`).
    let rounds = RoundState()
    /// The conflicts Local Changes' clone is stopped on (`Conflicts.swift`).
    let conflicts = ConflictsModel()
    /// Live review sync and Plan Review (`PlanReview.swift`).
    let live = LiveState()
    /// Automated PR triggers (`Triggers.swift`).
    let triggers: TriggerRunner

    init() {
        var failure: String?
        do {
            engine = try Engine.open()
        } catch {
            engine = nil
            failure = "\(error)"
        }
        preferences = Preferences(engine: engine)
        agent = AgentModel(engine: engine)
        around = Around(engine: engine)
        triggers = TriggerRunner(engine: engine)
        error = failure
        if !Driver.isDriving {
            folders = NativeState.shared.stored.localFolders.filter {
                FileManager.default.fileExists(atPath: $0)
            }
        }
        agent.wire(to: self)
    }

    var place: Place {
        if case .place(let place) = destination { place } else { .everything }
    }

    /// The lists in the Place shown, as the core's reading of the filter leaves them.
    var visibleSections: [QueueSection] {
        (lists.shown ?? sections).filter { place.holds($0.kind) }
    }

    var pull: PullRow? {
        sections.lazy.flatMap(\.pulls).first { $0.key == selectedPull }
    }

    func count(_ place: Place) -> Int {
        sections.filter { place.holds($0.kind) }.reduce(0) { $0 + $1.pulls.count }
    }

    func reload() async {
        guard let engine else {
            if error == nil { error = "No data to read. Start the app with scripts/run, which copies Red Pen’s." }
            return
        }
        do {
            sections = try await engine.lists("")
            await readListsExtras()
            loaded = true
            error = nil
        } catch {
            self.error = "\(error)"
        }
    }

    /// Snoozes `pull`, or with no `snooze` Dismisses it, and moves the selection on to the row after it. Undo takes
    /// it off, and Redo puts the same hold back.
    func hold(_ pull: PullRow, _ snooze: Snooze?) async {
        let next = rowAfter(pull.key)
        guard await apply(hold: true, pull, snooze) else { return }
        registerInverse(of: true, pull, snooze)
        if selectedPull == pull.key { selectedPull = next }
    }

    /// Registers what undoes the hold (`held`) or the release just made. The inverse is registered before its own work
    /// starts, while the undo manager is still undoing or redoing, so it's filed as the redo or the undo it is.
    private func registerInverse(of held: Bool, _ pull: PullRow, _ snooze: Snooze?) {
        undoManager?.registerUndo(withTarget: self) { model in
            model.registerInverse(of: !held, pull, snooze)
            Task { @MainActor in
                await model.apply(hold: !held, pull, snooze)
                if held { model.selectedPull = pull.key }
            }
        }
        undoManager?.setActionName(snooze == nil ? "Dismiss" : "Snooze")
    }

    /// Holds or releases `pull` in the engine, then reads the lists again.
    @discardableResult
    private func apply(hold: Bool, _ pull: PullRow, _ snooze: Snooze?) async -> Bool {
        guard let engine else { return false }
        do {
            if hold { try await engine.hold(pull, snooze) } else { try await engine.release(pull.key) }
        } catch {
            self.error = "\(error)"
            return false
        }
        await reload()
        return true
    }

    /// The row shown after `key`, or before it at the end, so a hold leaves something selected.
    private func rowAfter(_ key: String) -> String? {
        let keys = visibleSections.flatMap(\.pulls).map(\.key)
        guard let at = keys.firstIndex(of: key) else { return nil }
        return keys.indices.contains(at + 1) ? keys[at + 1] : at > 0 ? keys[at - 1] : nil
    }

    /// What was said on `pull`: as kept, or else fetched from its Forge and kept, when a run may ask it. Its review
    /// comments come with it, so open changes of `pull` are shown again with them.
    func conversation(_ pull: PullRow) async -> [Said]? {
        guard let engine else { return nil }
        if let kept = try? await engine.conversation(pull) { return kept }
        guard !Driver.refusesForge else { return nil }
        do {
            let fetched = try await engine.fetchConversation(pull.key)
            if changes?.subject.pull == pull.key { await reloadMarks() }
            return fetched
        } catch {
            AppLog.shared.warning("the conversation on \(pull.key) wasn't fetched: \(said(error))")
            return nil
        }
    }

    func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.prompt = "Review"
        panel.message = "Choose a clone to review its branch."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        open(folder: url.path)
    }

    func open(folder: String) {
        if !folders.contains(folder) {
            folders.append(folder)
            if !Driver.isDriving {
                NativeState.shared.stored.localFolders = folders
            }
        }
        destination = .local(folder)
    }

    func loadChanges(_ folder: String) async {
        guard let engine else { return }
        loading = true
        defer { loading = false }
        do {
            let (local, files) = try await engine.changes(folder)
            live.localUpdatedOnDisk = false
            live.localTickCount = 0
            live.lastNotesStamp = (try? await engine.notesChanged()) ?? 0
            live.localListener = await engine.liveListener(local.key)
            await show(Subject(local: local, folder: folder), files: files) { $0.destination == .local(folder) }
        } catch {
            changes = nil
            self.error = "\(error)"
        }
    }

    /// Scrolls the diff to a tour's stop.
    func go(to stop: TourStop) {
        pin(stop)
        if let line = stop.line {
            jumpToLine = LinePlace(path: stop.path, line: line, oldSide: stop.oldSide)
        } else {
            jumpToFile = stop.path
        }
    }

    func log(_ message: String) {
        FileHandle.standardError.write(Data("\(message)\n".utf8))
        AppLog.shared.info(message)
    }
}

/// The engine's calls, each off the main thread: they read a database, run git or ask a Forge.
struct Engine: Sendable {
    let core: Core

    /// The engine over the folder of data `REDPEN_DATA` names (`scripts/run` and the drives give a copy), or else
    /// Red Pen's own, `~/.config/redpen`, shared with the GPUI app. A scripted run never falls back to it.
    static func open() throws -> Engine? {
        // The made-up pull requests, in memory (`Examples.swift`).
        if Examples.running { return Engine(core: try Core.examples(folder: Examples.folder.path)) }
        let folder: String
        if let named = ProcessInfo.processInfo.environment["REDPEN_DATA"] {
            folder = named
        } else {
            guard !Driver.isDriving else { return nil }
            let home = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".config/redpen")
            try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
            folder = home.path(percentEncoded: false)
        }
        // Every `redpen` the agents run reads this data: the specialists' collector is given only what this app has.
        setenv("REDPEN_SETTINGS", "\(folder)/settings.toml", 1)
        return Engine(core: try Core.open(folder: folder))
    }

    @concurrent func queue() async throws -> [QueueSection] {
        try core.loadQueue()
    }

    @concurrent func changes(_ folder: String) async throws -> (LocalChanges, [DiffFile]) {
        let local = try core.localChanges(folder: folder)
        return (local, parseDiff(local.patch))
    }

    @concurrent func notes(_ subject: Subject) async throws -> [DiffNote] {
        try core.loadNotes(subject: subject.key, repo: subject.repo, patch: subject.patch)
    }

    @concurrent func hold(_ pull: PullRow, _ snooze: Snooze?) async throws {
        try core.holdPull(key: pull.key, place: pull.place, snooze: snooze)
    }

    @concurrent func release(_ key: String) async throws {
        try core.releasePull(key: key)
    }

    @concurrent func conversation(_ pull: PullRow) async throws -> [Said]? {
        try core.loadConversation(key: pull.key, activity: pull.activity)
    }

    @concurrent func fetchConversation(_ key: String) async throws -> [Said] {
        try core.fetchConversation(key: key)
    }

    @concurrent func tour(_ subject: Subject) async throws -> TourView? {
        try core.loadTour(subject: subject.key, head: subject.head, patch: subject.patch)
    }
}
