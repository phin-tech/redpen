import AppKit
import SwiftUI

/// What the box under a line is writing: a new note, which may suggest a change, a reply to a note, a note's words
/// again, or a draft Answer to a review comment on the Forge.
enum ComposeTarget: Equatable {
    case line
    case reply(DiffNote)
    case edit(DiffNote)
    case answer(ForgeComment)

    var title: String {
        switch self {
        case .line: "Add Note"
        case .reply: "Reply"
        case .edit: "Save"
        case .answer: "Keep Answer"
        }
    }

    /// Said over the box, for all but a new note.
    var heading: String? {
        switch self {
        case .line: nil
        case .reply(let note): "Replying to \(note.by == "you" ? "your" : "\(note.by)’s") note"
        case .edit: "Editing the note"
        case .answer(let comment): "Answering \(comment.author)’s comment; posted only when you choose Post Reply"
        }
    }
}

/// What's being written in the box under a line, kept apart from the box so the rows being made again don't lose it,
/// and so a driven run can write in it, which a hidden window's text fields won't let it.
@MainActor @Observable
final class ComposerDraft {
    let target: ComposeTarget
    /// The code of the line it's under, which a suggested change starts from.
    let code: String
    var text = ""
    var ink = NoteInk.note
    var suggesting = false
    var suggestion = ""

    init(target: ComposeTarget, code: String) {
        self.target = target
        self.code = code
        suggestion = code
        if case .edit(let note) = target {
            text = note.body
            ink = note.kind
        }
    }

    var canSave: Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || suggesting }
}

/// What the diff hands back to the model about notes beyond adding one: the box's other targets, and the comment
/// selected, which a note's commands don't see.
struct NotesWiring {
    /// Counts asks to open the box for `ask`, so asking again opens it again.
    var asks = 0
    var ask = ComposeTarget.line
    /// A new note asked for from Suggest a Change, which starts suggesting one.
    var suggesting = false
    var save: (_ path: String, _ line: DiffLine, _ draft: ComposerDraft) -> Void = { _, _, _ in }
    var selectComment: (ForgeComment?) -> Void = { _ in }
    /// Whether a change can be suggested: in a pull request's changes, which go to a Forge.
    var canSuggest = false
}

/// Notes beyond writing one: the box's other targets, the comment selected, House note files, how notes are set, and
/// what posting an Answer or proposing a House note came to.
@MainActor @Observable
final class Noting {
    var asks = 0
    var ask = ComposeTarget.line
    var askSuggesting = false
    /// The review comment selected in the diff, which Answer acts on.
    var selectedComment: ForgeComment?
    /// How a note's words are set (`NoteStyle.swift`).
    var style = NoteWords.defaultStyle {
        didSet { NoteWords.style = style }
    }
    var styleLoaded = false
    /// House note files read for a pull request at a head, by `key@head`, so showing whole files or what's new
    /// places them again without reading them again.
    @ObservationIgnored var houseRead: [String: [HouseFile]] = [:]
    var posting = false
    /// What the last post or proposal came to.
    var said: String?

    func open(_ target: ComposeTarget, suggesting: Bool = false) {
        ask = target
        askSuggesting = suggesting
        asks += 1
    }
}

extension AppModel {
    var notesWiring: NotesWiring {
        NotesWiring(
            asks: noting.asks, ask: noting.ask, suggesting: noting.askSuggesting,
            save: { [weak self] path, line, draft in Task { await self?.keep(draft, path: path, line: line) } },
            selectComment: { [weak self] comment in self?.noting.selectedComment = comment },
            canSuggest: changes?.subject.pull != nil)
    }

    /// The comment the Changes menu's Answer acts on.
    var selectedComment: ForgeComment? {
        guard let comment = noting.selectedComment, changes?.comments.contains(comment) == true else { return nil }
        return comment
    }

    /// Keeps what the box under `line` of `path` says, as its target wants.
    func keep(_ draft: ComposerDraft, path: String, line: DiffLine) async {
        let body = draft.text.trimmingCharacters(in: .whitespacesAndNewlines)
        switch draft.target {
        case .line where draft.suggesting:
            await suggest(path: path, line: line, ink: draft.ink, body: body, suggestion: draft.suggestion)
        case .line:
            await addNote(path: path, line: line, ink: draft.ink, body: body)
        case .reply(let note):
            await reply(to: note, body: body)
        case .edit(let note):
            await edit(note, body: body, ink: draft.ink)
        case .answer(let comment):
            await answer(comment, code: line.text, body: body)
        }
    }

    /// Replies to `note`, in its thread. Undo deletes the reply. An agent's note, or one an agent has replied in, has
    /// its agent told, as the GPUI app tells it, since it's the one to answer.
    func reply(to note: DiffNote, body: String) async {
        guard let engine, let subject = changes?.subject else { return }
        do {
            let id = try await engine.reply(note.id, head: subject.head, body: body)
            await reloadMarks()
            let ref = NoteRef(id)
            registerUndo("Reply", undo: { model in await model.deleteThread(ref) },
                         redo: { model in await model.restoreThread(ref) })
            tellAgent(about: note, reply: body)
        } catch {
            reviewing.problem = said(error)
        }
    }

    /// Tells the agent of the pull request's conversation about a reply in a thread it wrote in. Local Changes' agent
    /// is the one writing them, and gets Rounds instead; a driven run starts no agent.
    private func tellAgent(about note: DiffNote, reply body: String) {
        guard let pull, pull.key == changes?.subject.pull, !Driver.isDriving else { return }
        let root = note.replyTo ?? note.id
        let thread = changes?.notes.filter { $0.id == root || $0.replyTo == root } ?? []
        guard thread.contains(where: { $0.by != "you" }) else { return }
        let topic = pull.agentTopic
        let subjectKey = changes?.subject.key
        agent.send(
            "Replying to note #\(root) on \(note.path):\(note.line): \(body)\n\n"
                + "(Answer inline on this note thread using the `note` tool with `reply_to: \(root)`.)",
            topic: topic
        )
        // Watch the agent's turn and refresh the diff's notes automatically as it works and when it finishes,
        // so its reply appears inline right away.
        Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(2))
                guard let self, self.changes?.subject.key == subjectKey else { break }
                await self.reloadMarks()
                if !self.agent.isBusy(for: topic) { break }
            }
        }
    }

    /// Puts `body` and `ink` in place of `note`'s words and ink. Undo puts back what it said.
    func edit(_ note: DiffNote, body: String, ink: NoteInk) async {
        guard let subject = changes?.subject.key else { return }
        let (was, wasInk) = (note.body, note.kind)
        guard await act({ try await $0.editWords(note.id, body: body, ink: ink, subject: subject) }) else { return }
        registerUndo("Edit Note",
                     undo: { model in await model.act { try await $0.editWords(note.id, body: was, ink: wasInk,
                                                                                 subject: subject) } },
                     redo: { model in await model.act { try await $0.editWords(note.id, body: body, ink: ink,
                                                                                 subject: subject) } })
    }

    /// Writes a note on `line` suggesting `suggestion` in place of its code. Undo deletes it.
    func suggest(path: String, line: DiffLine, ink: NoteInk, body: String, suggestion: String) async {
        guard let engine, let subject = changes?.subject, let number = line.new ?? line.old else { return }
        do {
            let id = try await engine.suggest(subject, path: path, line: number, oldSide: line.new == nil,
                                              code: line.text, ink: ink, body: body, suggestion: suggestion)
            await reloadMarks()
            let ref = NoteRef(id)
            registerUndo("Suggest a Change", undo: { model in await model.deleteThread(ref) },
                         redo: { model in await model.restoreThread(ref) })
        } catch {
            reviewing.problem = said(error)
        }
    }

    /// Keeps a draft Answer of yours to `comment`, on its line. Undo deletes it.
    func answer(_ comment: ForgeComment, code: String, body: String) async {
        guard let engine, let subject = changes?.subject, let key = subject.pull,
              let root = comment.root ?? comment.id
        else {
            reviewing.problem = "That comment came without the Forge’s number for it, so it can’t be answered."
            return
        }
        do {
            let id = try await engine.draftAnswer(
                key, repo: subject.repo, head: subject.head, path: comment.path, line: comment.line,
                oldSide: comment.oldSide, code: code, comment: root, body: body)
            await reloadMarks()
            let ref = NoteRef(id)
            registerUndo("Answer", undo: { model in await model.deleteThread(ref) },
                         redo: { model in await model.restoreThread(ref) })
        } catch {
            reviewing.problem = said(error)
        }
    }

    /// Posts the draft Answer `note` to the comment it answers, as you. A driven run never does.
    func postAnswer(_ note: DiffNote) async {
        guard let engine, let key = changes?.subject.pull, note.answers != nil, !noting.posting else { return }
        if Driver.refusesWrite(to: Driver.repo(ofKey: key)) {
            reviewing.problem = "A driven run never posts to a Forge."
            return
        }
        noting.posting = true
        defer { noting.posting = false }
        do {
            let url = try await engine.postAnswer(key, note.id)
            noting.said = "Your answer is on the Forge."
            log("posted an answer: \(url)")
            await reloadMarks()
        } catch {
            // The draft stays, to post again once whatever's wrong is put right.
            reviewing.problem = said(error)
        }
    }

    /// Opens a pull request adding House note `note` as a file in `docs/house-notes/`. A driven run never does.
    func proposeHouse(_ note: DiffNote) async {
        guard let engine, let key = changes?.subject.pull, note.kind == .house, !note.posted, !noting.posting
        else { return }
        if Driver.refusesWrite(to: Driver.repo(ofKey: key)) {
            reviewing.problem = "A driven run never proposes to a Forge."
            return
        }
        noting.posting = true
        defer { noting.posting = false }
        do {
            let url = try await engine.proposeHouse(key, note.id)
            noting.said = "Proposed. It’s the team’s once that pull request merges."
            log("proposed a House note: \(url)")
            await reloadMarks()
        } catch {
            reviewing.problem = said(error)
        }
    }

    // MARK: Threads deleted and put back

    /// Deletes the note `ref` names with its replies, kept so Undo can put them all back.
    @discardableResult
    func deleteThread(_ ref: NoteRef) async -> Bool {
        guard let engine else { return false }
        do {
            removedThreads[ref.id] = try await engine.deleteThread(ref.id)
            if reviewing.selectedNote == ref.id { reviewing.selectedNote = nil }
            await reloadMarks()
            return true
        } catch {
            reviewing.problem = said(error)
            return false
        }
    }

    func restoreThread(_ ref: NoteRef) async {
        guard let engine, let removed = removedThreads.removeValue(forKey: ref.id) else { return }
        do {
            ref.id = try await engine.restoreThread(removed)
            await reloadMarks()
        } catch {
            reviewing.problem = said(error)
        }
    }

    // MARK: House note files

    /// Reads the House note files of the changes shown and places them on the patch shown: Local Changes' from their
    /// folder as it is, a pull request's at its head from a clone of yours, else from its Forge (never in a driven
    /// run, which gives a clone of its own).
    func showHouseFiles() async {
        guard let engine, let current = changes else { return }
        let subject = current.subject
        var read: [HouseFile]
        if let folder = subject.folder {
            read = await engine.houseLocal(folder)
        } else if let key = subject.pull {
            let asked = "\(key)@\(subject.head)"
            if let kept = noting.houseRead[asked] {
                read = kept
            } else {
                let folders: [String]?? = Driver.isDriving ? DrivenLook.clones.map { .some($0) } : .some(nil)
                var found: [HouseFile]?
                if let folders {
                    found = await engine.houseInClone(subject.repo, head: subject.head, folders: folders)
                }
                if found == nil, !Driver.refusesForge {
                    found = try? await engine.houseFromForge(key)
                }
                read = found ?? []
                noting.houseRead[asked] = read
            }
        } else {
            return
        }
        let patch = current.look.wide ?? current.look.sincePatch ?? subject.patch
        let placed = placeHouseFiles(files: read, patch: patch)
        guard let now = changes, now.subject == subject, now.look.wide == current.look.wide,
              now.look.sincePatch == current.look.sincePatch, now.house != placed else { return }
        loads += 1
        changes?.house = placed
        changes?.version = loads
    }
}

/// Threads deleted in this run, by the id their note had, so Undo can put each back.
@MainActor private var removedThreads: [Int64: [RemovedNote]] = [:]

/// What showing House note files again waits on: other changes, another head, a changed patch, or the files shown
/// whole or only what's new. Not the notes, which change the changes' version but not the files.
struct HouseAsk: Hashable {
    let key: String
    let head: String
    let patch: Int
    let wide: Int?
    let since: Int?

    init(_ changes: Changes) {
        key = changes.subject.key
        head = changes.subject.head
        patch = changes.subject.patch.utf8.count
        wide = changes.look.wide?.utf8.count
        since = changes.look.sincePatch?.utf8.count
    }
}

extension Engine {
    @concurrent func reply(_ id: Int64, head: String, body: String) async throws -> Int64 {
        try core.replyToNote(id: id, head: head, body: body)
    }

    @concurrent func editWords(_ id: Int64, body: String, ink: NoteInk, subject: String) async throws {
        try core.editNoteWords(id: id, body: body, ink: ink, subject: subject)
    }

    @concurrent func suggest(
        _ subject: Subject, path: String, line: UInt32, oldSide: Bool, code: String, ink: NoteInk, body: String,
        suggestion: String
    ) async throws -> Int64 {
        try core.writeSuggestion(
            subject: subject.key, repo: subject.repo, head: subject.head, path: path, line: line, oldSide: oldSide,
            code: code, ink: ink, body: body, suggestion: suggestion)
    }

    @concurrent func draftAnswer(
        _ key: String, repo: String, head: String, path: String, line: UInt32, oldSide: Bool, code: String,
        comment: UInt64, body: String
    ) async throws -> Int64 {
        try core.draftAnswer(
            key: key, repo: repo, head: head, path: path, line: line, oldSide: oldSide, code: code,
            comment: comment, body: body)
    }

    @concurrent func answerDraft(_ id: Int64) async throws -> AnswerDraft? { try core.answerDraft(id: id) }

    /// Posts to the Forge. Only `AppModel.postAnswer` calls it, and never in a driven run.
    @concurrent func postAnswer(_ key: String, _ id: Int64) async throws -> String {
        try core.postAnswer(key: key, id: id)
    }

    /// Writes to the Forge. Only `AppModel.proposeHouse` calls it, and never in a driven run.
    @concurrent func proposeHouse(_ key: String, _ id: Int64) async throws -> String {
        try core.proposeHouseNote(key: key, id: id)
    }

    @concurrent func houseFile(_ id: Int64, viewer: String) async throws -> HouseNoteFile {
        try core.houseNoteFile(id: id, viewer: viewer)
    }

    @concurrent func deleteThread(_ id: Int64) async throws -> [RemovedNote] { try core.deleteNoteThread(id: id) }

    @concurrent func restoreThread(_ notes: [RemovedNote]) async throws -> Int64 {
        try core.restoreNoteThread(notes: notes)
    }

    @concurrent func keepConversation(_ key: String, activity: Int64, comments: String) async throws -> UInt32 {
        try core.keepConversation(key: key, activity: activity, comments: comments)
    }

    @concurrent func houseLocal(_ folder: String) async -> [HouseFile] { houseFilesLocal(folder: folder) }

    @concurrent func houseInClone(_ repo: String, head: String, folders: [String]?) async -> [HouseFile]? {
        core.houseFilesInClone(repo: repo, head: head, folders: folders)
    }

    /// Asks the Forge. Never in a driven run.
    @concurrent func houseFromForge(_ key: String) async throws -> [HouseFile] {
        try core.houseFilesFromForge(key: key)
    }

    @concurrent func noteStyle() async -> NoteStyle { core.noteStyle() }

    @concurrent func setNoteStyle(_ style: NoteStyle) async throws { try core.setNoteStyle(style: style) }
}

extension DiffRows {
    /// What's on one line, a thread at a time: each of the Forge's comments, its thread's Answers after its last one,
    /// then each note with its replies under it. An Answer or a reply whose comment or note isn't here stands alone.
    static func threaded(_ comments: [ForgeComment], _ notes: [DiffNote]) -> [DiffRow] {
        var rows: [DiffRow] = []
        var left = notes
        let roots = comments.map { $0.root ?? $0.id }
        for (at, comment) in comments.enumerated() {
            rows.append(.comment(comment))
            guard let root = roots[at], !roots[(at + 1)...].contains(root) else { continue }
            rows += left.filter { $0.answers == root }.map(DiffRow.note)
            left.removeAll { $0.answers == root }
        }
        let byID = Dictionary(left.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        /// The note that starts `note`'s thread on this line, following replies as far as they go here.
        func root(of note: DiffNote) -> Int64 {
            var at = note
            for _ in 0..<left.count {
                guard let parent = at.replyTo.flatMap({ byID[$0] }) else { break }
                at = parent
            }
            return at.id
        }
        for note in left where root(of: note) == note.id {
            rows.append(.note(note))
            rows += left.filter { $0.id != note.id && root(of: $0) == note.id }.map(DiffRow.note)
        }
        return rows
    }
}

/// The Changes menu's commands for replies, edits, suggestions, Answers and House notes, in `AppCommands.changes`.
@MainActor enum NotesCommands {
    static let all: [AppCommand] = [
        AppCommand(id: "changes.reply", name: "Reply…", place: MenuPlace(spot: .changes, section: 1),
                   key: CommandKey("r", [.command, .control]), keywords: ["reply", "answer", "thread", "note"],
                   title: { context in
                       context.note == nil && context.comment != nil ? "Answer the Comment…" : nil
                   },
                   isEnabled: { $0.note != nil || $0.comment?.id != nil }) { context in
            if let note = context.note {
                context.model.noting.open(.reply(note))
            } else if let comment = context.comment {
                context.model.noting.open(.answer(comment))
            }
        },
        AppCommand(id: "changes.edit-note", name: "Edit Note…", place: MenuPlace(spot: .changes, section: 1),
                   key: CommandKey("e", [.command, .control]), keywords: ["words", "change", "reword", "note"],
                   isEnabled: { $0.note.map { !$0.posted } ?? false }) { context in
            if let note = context.note { context.model.noting.open(.edit(note)) }
        },
        AppCommand(id: "changes.suggest", name: "Suggest a Change…", place: MenuPlace(spot: .changes, section: 1),
                   keywords: ["suggestion", "code", "fix", "note"],
                   isEnabled: { $0.model.showsPullChanges }) { context in
            context.model.noting.open(.line, suggesting: true)
        },
        AppCommand(id: "changes.propose", name: "Propose as a House Note File",
                   place: MenuPlace(spot: .changes, section: 1), keywords: ["house", "team", "file", "pull request"],
                   isEnabled: { context in
                       context.model.showsPullChanges && context.note.map { $0.kind == .house && !$0.posted } == true
                   }) { context in
            if let note = context.note { Task { await context.model.proposeHouse(note) } }
        },
    ]
}

extension CommandContext {
    /// The review comment selected in the pull request's changes shown.
    var comment: ForgeComment? { model.showsPullChanges ? model.selectedComment : nil }
}
