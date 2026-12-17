import AppKit
import Observation
import SwiftUI

/// What a diff is of: a branch's Local Changes, or a pull request. Notes, Viewed files and tours are kept on its key.
struct Subject: Equatable {
    /// The clone, for Local Changes.
    var folder: String?
    /// The pull request, by `PullRow.key`.
    var pull: String?
    var key: String
    var repo: String
    var head: String
    var base: String
    var name: String
    var patch: String

    init(local: LocalChanges, folder: String) {
        self.folder = folder
        pull = nil
        key = local.key
        repo = local.repo
        head = local.head
        base = local.base
        name = local.name
        patch = local.patch
    }

    init(pull: PullRow, head: String, patch: String) {
        folder = nil
        self.pull = pull.key
        key = pull.key
        repo = pull.repo
        self.head = head
        base = pull.base
        name = pull.title
        self.patch = patch
    }
}

extension Changes {
    var folder: String? { subject.folder }
}

/// Which of a pull request's parts the detail shows.
enum PullShowing: String, CaseIterable {
    case description, changes, checks

    var title: String {
        switch self {
        case .description: "Description"
        case .changes: "Changes"
        case .checks: "Checks"
        }
    }
}

/// The state of reviewing changes that the window shares with its menus.
struct Reviewing {
    var showing = PullShowing.description
    /// The window's columns: the sidebar steps aside while a pull request's changes are shown, to give the diff room.
    var columns = NavigationSplitViewVisibility.all
    /// A patch file to read in place of asking the Forge, which a driven run must never do.
    var patchFile: String?
    /// The note selected in the diff, which the Changes menu acts on.
    var selectedNote: Int64?
    /// The file of whatever's selected in the diff, which Mark Viewed acts on.
    var currentFile: String?
    /// Asks the diff to open the box for a note under its selected line: counts, so asking again opens it again.
    var composeRequests = 0
    var composingReview = false
    var posting = false
    /// What the last action on the review came to, said in the sheet.
    var said: String?
    /// Why an action on a note or a file failed, said in an alert over the diff rather than over the lists.
    var problem: String?
}

extension NoteInk: CaseIterable {
    public static var allCases: [NoteInk] { [.wrong, .consider, .note, .house] }

    var title: String {
        switch self {
        case .wrong: "Wrong"
        case .consider: "Consider"
        case .note: "Note"
        case .house: "House Note"
        }
    }

    /// The design's inks: vermilion for what's wrong, warm amber for what could be better, pencil for a note, slate-teal
    /// for what the team knows.
    var color: NSColor {
        switch self {
        case .wrong: RedPenTheme.nsVermilion
        case .consider: RedPenTheme.nsTourInk
        case .note: .secondaryLabelColor
        case .house: RedPenTheme.nsHouseInk
        }
    }

    var symbol: String {
        switch self {
        case .wrong: "xmark.octagon"
        case .consider: "lightbulb"
        case .note: "pencil"
        case .house: "house"
        }
    }

    /// The digit of its key, ⌃⌥1 to ⌃⌥4, in the composer and the Changes menu.
    var digit: Character {
        switch self {
        case .wrong: "1"
        case .consider: "2"
        case .note: "3"
        case .house: "4"
        }
    }
}

extension ReviewVerdict: CaseIterable {
    public static var allCases: [ReviewVerdict] { [.comment, .approve, .requestChanges] }

    var title: String {
        switch self {
        case .approve: "Approve"
        case .comment: "Comment"
        case .requestChanges: "Request Changes"
        }
    }
}

/// A deleted note's id, which changes each time Undo puts it back, so Redo deletes the note that's there now.
@MainActor final class NoteRef {
    var id: Int64
    init(_ id: Int64) { self.id = id }
}

extension AppModel {
    var selectedNote: DiffNote? {
        guard let id = reviewing.selectedNote else { return nil }
        return changes?.notes.first { $0.id == id }
    }

    /// Whether the changes on show are the selected pull request's.
    var showsPullChanges: Bool {
        guard case .place = destination, reviewing.showing == .changes, let key = selectedPull else { return false }
        return changes?.subject.pull == key
    }

    /// Reads the pull request's changes: from the patch a driven run was given, or else from its Forge.
    func loadPullChanges(_ pull: PullRow) async {
        guard let engine else { return }
        loading = true
        defer { loading = false }
        do {
            let patch: String
            if let file = reviewing.patchFile {
                patch = try String(contentsOfFile: file, encoding: .utf8)
            } else if Driver.refusesForge {
                throw ReviewError("A driven run never asks the Forge: give it a patch with pull-patch first.")
            } else {
                patch = try await engine.pullDiff(pull.key)
            }
            // A driven run may give the head too, to match a clone of its own (`DriverLook.swift`).
            let head = if let given = DrivenLook.head { given } else { try await engine.pullHead(pull.key) }
            let files = await engine.parse(patch)
            // The Forge's review comments are in the pull request's conversation, fetched if it was never kept.
            _ = await conversation(pull)
            await show(Subject(pull: pull, head: head, patch: patch), files: files) { model in
                model.selectedPull == pull.key && model.reviewing.showing == .changes
            }
        } catch {
            changes = nil
            self.error = "\(error)"
        }
    }

    /// Shows `subject`'s changes with its notes, Viewed files, review comments and tour, if it's still what's wanted.
    func show(_ subject: Subject, files: [DiffFile], still: (AppModel) -> Bool) async {
        guard let engine else { return }
        do {
            let started = ContinuousClock.now
            let (notes, comments, viewed) = try await engine.marks(subject, activity: activity(of: subject))
            let tour = try await engine.tour(subject)
            let previous = changes?.subject.key
            guard still(self) else { return }
            loads += 1
            let kept = changes?.subject == subject ? changes?.look : nil
            changes = Changes(subject: subject, files: sortedByFolder(files), notes: notes, comments: comments,
                              viewed: viewed, tour: tour, version: loads)
            // The inspector is the tour's; with none it would only say so, taking the diff's room.
            if subject.key != previous {
                showsTour = tour != nil
                reviewing.selectedNote = nil
            }
            error = nil
            let lines = files.reduce(0) { $0 + $1.lines.count }
            log("read and parsed \(files.count) files, \(lines) rows in \(started.duration(to: .now))")
            // What's new since the last look, and the whole files (`DiffLook.swift`).
            await lookAfterShowing(kept: kept)
        } catch {
            changes = nil
            self.error = "\(error)"
        }
    }

    private func activity(of subject: Subject) -> Int64? {
        guard let key = subject.pull else { return nil }
        return sections.lazy.flatMap(\.pulls).first { $0.key == key }?.activity
    }

    /// Reads the notes and Viewed files again after a change to them, keeping the diff where it is.
    func reloadMarks() async {
        guard let engine, var current = changes else { return }
        do {
            let (notes, comments, viewed) = try await engine.marks(
                current.subject, activity: activity(of: current.subject))
            guard changes?.subject.key == current.subject.key else { return }
            current.notes = notes
            current.comments = comments
            current.viewed = viewed
            loads += 1
            current.version = loads
            changes = current
        } catch {
            reviewing.problem = said(error)
        }
    }

    // MARK: Notes

    /// Writes a note on `line` in `ink`. Undo deletes it, and Redo puts it back.
    func addNote(path: String, line: DiffLine, ink: NoteInk = .note, body: String) async {
        guard let engine, let subject = changes?.subject, let number = line.new ?? line.old else { return }
        do {
            let id = try await engine.write(
                subject, path: path, line: number, oldSide: line.new == nil, code: line.text, ink: ink, body: body)
            await reloadMarks()
            let ref = NoteRef(id)
            registerUndo("Add Note", undo: { model in await model.deleteThread(ref) },
                         redo: { model in await model.restoreThread(ref) })
        } catch {
            reviewing.problem = said(error)
        }
    }

    func toggleResolved(_ note: DiffNote) async {
        let resolved = !note.resolved
        await setResolved(note.id, resolved)
        registerUndo(resolved ? "Resolve Note" : "Reopen Note",
                     undo: { model in await model.setResolved(note.id, !resolved) },
                     redo: { model in await model.setResolved(note.id, resolved) })
    }

    private func setResolved(_ id: Int64, _ resolved: Bool) async {
        await act { try await $0.resolve(id, resolved) }
    }

    func togglePromoted(_ note: DiffNote) async {
        let promoted = !note.promoted
        guard await setPromoted(note.id, promoted) else { return }
        registerUndo(promoted ? "Add to Review" : "Leave Out of Review",
                     undo: { model in await model.setPromoted(note.id, !promoted) },
                     redo: { model in await model.setPromoted(note.id, promoted) })
    }

    @discardableResult
    private func setPromoted(_ id: Int64, _ promoted: Bool) async -> Bool {
        await act { try await $0.promote(id, promoted) }
    }

    func setInk(_ note: DiffNote, _ ink: NoteInk) async {
        guard note.kind != ink, let subject = changes?.subject.key else { return }
        let was = note.kind
        await act { try await $0.ink(note.id, ink, subject) }
        registerUndo("Change Ink",
                     undo: { model in await model.act { try await $0.ink(note.id, was, subject) } },
                     redo: { model in await model.act { try await $0.ink(note.id, ink, subject) } })
    }

    /// Deletes `note` with its replies, as the database does; Undo puts back all of them.
    func delete(_ note: DiffNote) async {
        let ref = NoteRef(note.id)
        guard await deleteThread(ref) else { return }
        registerUndo("Delete Note", undo: { model in await model.restoreThread(ref) },
                     redo: { model in await model.deleteThread(ref) })
    }

    /// Runs one call on the engine, then reads the notes again; false, and says why, if it failed.
    @discardableResult
    func act(_ call: (Engine) async throws -> Void) async -> Bool {
        guard let engine else { return false }
        do {
            try await call(engine)
        } catch {
            reviewing.problem = said(error)
            return false
        }
        await reloadMarks()
        return true
    }

    /// Registers `undo`, whose own undo is `redo`, so each files the other while it runs.
    func registerUndo(
        _ name: String, undo: @escaping @MainActor (AppModel) async -> Void,
        redo: @escaping @MainActor (AppModel) async -> Void
    ) {
        guard let manager = undoManager else { return }
        // An action registers once its engine call is done, after its event, so the group the event opened may hold
        // an earlier action's undo too; each action is closed into a group of its own, to be undone on its own. While
        // undoing or redoing, the manager's own group takes the inverse.
        let ownGroup = !manager.isUndoing && !manager.isRedoing
        if ownGroup {
            while manager.groupingLevel > 0 { manager.endUndoGrouping() }
            manager.beginUndoGrouping()
        }
        manager.registerUndo(withTarget: self) { model in
            MainActor.assumeIsolated {
                model.registerUndo(name, undo: redo, redo: undo)
                Task { @MainActor in await undo(model) }
            }
        }
        manager.setActionName(name)
        if ownGroup { manager.endUndoGrouping() }
    }

    // MARK: Viewed

    func toggleViewed(_ path: String) async {
        guard let current = changes else { return }
        let viewed = !current.viewed.contains(path)
        await setViewed(path, viewed)
        registerUndo(viewed ? "Mark Viewed" : "Mark Not Viewed",
                     undo: { model in await model.setViewed(path, !viewed) },
                     redo: { model in await model.setViewed(path, viewed) })
    }

    private func setViewed(_ path: String, _ viewed: Bool) async {
        guard let subject = changes?.subject else { return }
        await act { try await $0.viewed(subject, path, viewed) }
    }

    // MARK: Review

    /// Notes waiting to go in your review: not replies or Answers, which go to their own threads.
    var promotedNotes: [DiffNote] {
        changes?.notes.filter { $0.promoted && !$0.posted && $0.replyTo == nil && $0.answers == nil } ?? []
    }

    func openReview() {
        guard showsPullChanges else { return }
        reviewing.said = nil
        reviewing.composingReview = true
    }

    func draft(summary: String, verdict: ReviewVerdict) async -> Result<ReviewDraft, Error>? {
        guard let engine, let subject = changes?.subject else { return nil }
        do {
            return .success(try await engine.draft(subject, summary: summary, verdict: verdict))
        } catch {
            return .failure(error)
        }
    }

    /// Posts your review to the Forge, as you. A driven run never does: it may show the sheet and cancel it.
    func postReview(summary: String, verdict: ReviewVerdict) async {
        guard let engine, let subject = changes?.subject, let key = subject.pull, !reviewing.posting else { return }
        if Driver.refusesWrite(to: Driver.repo(ofKey: key)) {
            reviewing.said = "A driven run never posts to a Forge."
            return
        }
        reviewing.posting = true
        defer { reviewing.posting = false }
        do {
            let url = try await engine.post(key, patch: subject.patch, summary: summary, verdict: verdict)
            reviewing.composingReview = false
            log("posted a review: \(url)")
            await reloadMarks()
        } catch {
            reviewing.said = said(error)
        }
    }
}

/// What went wrong, in the engine's own words rather than its error's case.
func said(_ error: Error) -> String {
    switch error {
    case FfiError.Database(let message), FfiError.Local(let message), FfiError.Other(let message): message
    default: "\(error)"
    }
}

struct ReviewError: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

/// The files of a diff in the order the file list shows them: by folder, then name.
func sortedByFolder(_ files: [DiffFile]) -> [DiffFile] {
    files.sorted { a, b in
        let (folderA, folderB) = (folder(of: a.path), folder(of: b.path))
        return folderA == folderB ? a.path < b.path : folderA < folderB
    }
}

func folder(of path: String) -> String {
    (path as NSString).deletingLastPathComponent
}

extension Engine {
    @concurrent func parse(_ patch: String) async -> [DiffFile] { parseDiff(patch) }

    @concurrent func pullDiff(_ key: String) async throws -> String { try core.pullDiff(key: key) }

    @concurrent func pullHead(_ key: String) async throws -> String { try core.pullHead(key: key) }

    /// Everything kept on the diff's lines: notes, the Forge's comments, and the files marked Viewed.
    @concurrent func marks(_ subject: Subject, activity: Int64?) async throws
        -> ([DiffNote], [ForgeComment], Set<String>)
    {
        let notes = try core.loadNotes(subject: subject.key, repo: subject.repo, patch: subject.patch)
        let comments = try activity.map {
            try core.forgeComments(key: subject.key, activity: $0, patch: subject.patch)
        } ?? []
        let viewed = try core.viewedPaths(subject: subject.key, patch: subject.patch)
        return (notes, comments, Set(viewed))
    }

    @concurrent func write(
        _ subject: Subject, path: String, line: UInt32, oldSide: Bool, code: String, ink: NoteInk, body: String
    ) async throws -> Int64 {
        try core.writeNote(
            subject: subject.key, repo: subject.repo, head: subject.head, path: path, line: line,
            oldSide: oldSide, code: code, ink: ink, body: body)
    }

    @concurrent func resolve(_ id: Int64, _ resolved: Bool) async throws {
        try core.resolveNote(id: id, resolved: resolved)
    }

    @concurrent func promote(_ id: Int64, _ promoted: Bool) async throws {
        try core.promoteNote(id: id, promoted: promoted)
    }

    @concurrent func ink(_ id: Int64, _ ink: NoteInk, _ subject: String) async throws {
        try core.setNoteInk(id: id, ink: ink, subject: subject)
    }

    @concurrent func viewed(_ subject: Subject, _ path: String, _ viewed: Bool) async throws {
        try core.setViewed(subject: subject.key, patch: subject.patch, path: path, viewed: viewed)
    }

    @concurrent func draft(_ subject: Subject, summary: String, verdict: ReviewVerdict) async throws -> ReviewDraft {
        try core.reviewDraft(
            subject: subject.key, repo: subject.repo, patch: subject.patch, summary: summary, verdict: verdict)
    }

    /// Posts to the Forge. Only `AppModel.postReview` calls it, and never in a driven run.
    @concurrent func post(_ key: String, patch: String, summary: String, verdict: ReviewVerdict) async throws
        -> String
    {
        try core.postReview(key: key, patch: patch, summary: summary, verdict: verdict)
    }
}
