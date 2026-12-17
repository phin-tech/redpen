import AppKit
import SwiftUI

/// Resolving the merge, rebase, cherry-pick or revert the clone of the open Local Changes is stopped on, as the GPUI
/// app's Resolve Conflicts mode does: each conflict shown with its two sides, a side, both, lines of your own or the
/// agent's proposal chosen for it, and the files written and staged and the operation gone on with once each has one.
/// What's chosen is kept here, by each conflict's fingerprint, until it's written (`ffi/src/conflicts.rs`).
@MainActor @Observable
final class ConflictsModel {
    /// The clone read, and what it's stopped on; none when it isn't.
    var folder: String?
    var view: ConflictsView?
    /// What's chosen for each conflict in a file, by its fingerprint.
    var choices: [String: HunkChoice] = [:]
    /// What's chosen for each file kept or deleted whole, by its path.
    var wholeFiles: [String: FilePick] = [:]
    /// The conflict shown: `ConflictItem.id`.
    var focused: String?
    /// What the last write, continue, skip or abort came to.
    var said: String?
    var running = false
    var confirmingAbort = false
    /// The lines being written for a conflict, in the editor sheet.
    var editing: ConflictEdit?

    /// Whether the conflicts are what the window shows: the open Local Changes' clone is stopped on some.
    func shown(in model: AppModel) -> Bool {
        guard let folder, view != nil, case .local(let open) = model.destination else { return false }
        return open == folder
    }

    /// Every conflict, in the order the list shows them.
    var items: [ConflictItem] {
        (view?.files ?? []).flatMap { file -> [ConflictItem] in
            file.kind == .content
                ? file.hunks.map { ConflictItem(file: file, hunk: $0) }
                : [ConflictItem(file: file, hunk: nil)]
        }
    }

    var current: ConflictItem? {
        items.first { $0.id == focused }
    }

    func isDecided(_ item: ConflictItem) -> Bool {
        if let hunk = item.hunk { return choices[hunk.fingerprint] != nil }
        return wholeFiles[item.file.path] != nil
    }

    var decided: Int { items.filter(isDecided).count }

    func proposal(for item: ConflictItem) -> ConflictProposalView? {
        view?.proposals.first { $0.path == item.file.path && $0.hunk == item.hunk?.fingerprint }
    }

    /// Each file with something chosen for all of it, as it's to be written.
    var resolutions: [FileResolution] {
        (view?.files ?? []).compactMap { file in
            if let whole = wholeFiles[file.path] {
                return FileResolution(path: file.path, fingerprint: file.fingerprint, hunks: [], whole: whole)
            }
            guard file.kind == .content, !file.hunks.isEmpty else { return nil }
            let chosen = file.hunks.compactMap { choices[$0.fingerprint] }
            guard chosen.count == file.hunks.count else { return nil }
            return FileResolution(path: file.path, fingerprint: file.fingerprint, hunks: chosen, whole: nil)
        }
    }

    /// Whether every conflict has something chosen, so the operation can go on.
    /// None left counts: once every file is staged, here or by hand, there's only going on.
    var ready: Bool { view?.canContinue == true && decided == items.count }

    /// Takes in what the clone says now, keeping the choices for conflicts still there.
    func take(_ view: ConflictsView?, folder: String) {
        if folder != self.folder {
            choices = [:]
            wholeFiles = [:]
            focused = nil
            said = nil
        }
        self.folder = folder
        self.view = view
        let hunks = Set((view?.files ?? []).flatMap { $0.hunks.map(\.fingerprint) })
        choices = choices.filter { hunks.contains($0.key) }
        let paths = Set((view?.files ?? []).map(\.path))
        wholeFiles = wholeFiles.filter { paths.contains($0.key) }
        if current == nil { focused = (items.first { !isDecided($0) } ?? items.first)?.id }
    }

    /// Moves to the next conflict, or the previous, round from one end to the other; `undecided` skips those chosen.
    func step(_ by: Int, undecided: Bool = false) {
        let all = items
        guard !all.isEmpty else { return }
        let at = all.firstIndex { $0.id == focused } ?? (by > 0 ? -1 : 0)
        for offset in 1...all.count {
            let item = all[((at + by * offset) % all.count + all.count) % all.count]
            if !undecided || !isDecided(item) {
                focused = item.id
                return
            }
        }
    }
}

/// When the conflicts are read again: as the open Local Changes change, and as they're read again.
struct ConflictsRead: Hashable {
    let destination: Destination?
    let version: Int?
}

/// One conflict: a conflict in a file, or a file kept or deleted whole.
struct ConflictItem: Identifiable, Equatable {
    let file: ConflictFileView
    let hunk: ConflictHunkView?

    var id: String { "\(file.path)#\(hunk?.fingerprint ?? "file")" }
}

/// The lines being written for a conflict.
struct ConflictEdit: Identifiable {
    let fingerprint: String
    let path: String
    var text: String
    var id: String { fingerprint }
}

extension HunkPick {
    var title: String {
        switch self {
        case .current: "Current"
        case .incoming: "Incoming"
        case .both: "Both"
        case .custom: "Edited"
        }
    }
}

extension FilePick {
    var title: String {
        switch self {
        case .keepFile: "Keep the File"
        case .deleteFile: "Delete the File"
        case .keepCurrent: "Keep Current"
        case .keepIncoming: "Keep Incoming"
        }
    }
}

extension ProposalPick {
    var title: String {
        switch self {
        case .current: "keep the current side"
        case .incoming: "keep the incoming side"
        case .both: "keep both"
        case .custom: "use these lines"
        case .keepFile: "keep the file"
        case .deleteFile: "delete the file"
        }
    }
}

extension ConflictFileView {
    /// How the file conflicts, said for its row and its page.
    func summary(_ view: ConflictsView) -> String {
        switch kind {
        case .content: hunks.count == 1 ? "1 conflict" : "\(hunks.count) conflicts"
        case .modifyDelete:
            keptByCurrent == true
                ? "Changed on \(view.currentTitle), deleted on \(view.incomingTitle)"
                : "Deleted on \(view.currentTitle), changed on \(view.incomingTitle)"
        case .bothDeleted: "Deleted on both sides"
        case .binary: "Not text: one side or the other"
        case .malformed: "Conflict markers that can’t be read\(problem.map { ": \($0)" } ?? "")"
        }
    }

    /// What can be chosen for it as a whole.
    var wholePicks: [FilePick] {
        switch kind {
        case .modifyDelete, .bothDeleted: [.keepFile, .deleteFile]
        case .binary: [.keepCurrent, .keepIncoming]
        case .content, .malformed: []
        }
    }
}

extension AppModel {
    /// Reads whether the clone at `folder` is stopped on conflicts, and what they are now.
    func readConflicts(_ folder: String) async {
        guard let engine else { return }
        do {
            conflicts.take(try await engine.conflicts(folder), folder: folder)
        } catch {
            // A read that fails once, as the poll's may while git is busy, keeps what was shown and chosen.
            if conflicts.folder != folder { conflicts.take(nil, folder: folder) }
            log("couldn't read the conflicts in \(folder): \(said(error))")
        }
    }

    /// Chooses `pick` for the conflict shown, and moves on to the next one with nothing chosen. Undo takes it back.
    func choose(_ pick: HunkPick, text: String? = nil) {
        guard let item = conflicts.current, let hunk = item.hunk else { return }
        let choice = HunkChoice(fingerprint: hunk.fingerprint, pick: pick, text: pick == .custom ? text : nil)
        setChoice(choice, for: hunk.fingerprint, at: item.id)
        conflicts.step(1, undecided: true)
    }

    /// Chooses `pick` for the file shown, as a whole.
    func choose(whole pick: FilePick) {
        guard let item = conflicts.current, item.hunk == nil, item.file.wholePicks.contains(pick) else { return }
        setWhole(pick, for: item.file.path, at: item.id)
        conflicts.step(1, undecided: true)
    }

    /// Takes back what's chosen for the conflict shown.
    func clearChoice() {
        guard let item = conflicts.current else { return }
        if let hunk = item.hunk { setChoice(nil, for: hunk.fingerprint, at: item.id) }
        else { setWhole(nil, for: item.file.path, at: item.id) }
    }

    private func setChoice(_ choice: HunkChoice?, for fingerprint: String, at id: String) {
        let before = conflicts.choices[fingerprint]
        conflicts.choices[fingerprint] = choice
        registerUndo("Choice", undo: { model in
            model.conflicts.choices[fingerprint] = before
            model.conflicts.focused = id
        }, redo: { model in
            model.conflicts.choices[fingerprint] = choice
            model.conflicts.focused = id
        })
    }

    private func setWhole(_ pick: FilePick?, for path: String, at id: String) {
        let before = conflicts.wholeFiles[path]
        conflicts.wholeFiles[path] = pick
        registerUndo("Choice", undo: { model in
            model.conflicts.wholeFiles[path] = before
            model.conflicts.focused = id
        }, redo: { model in
            model.conflicts.wholeFiles[path] = pick
            model.conflicts.focused = id
        })
    }

    /// Takes the agent's proposal for the conflict shown as its choice, and puts the proposal away.
    func applyProposal() async {
        guard let item = conflicts.current, let proposal = conflicts.proposal(for: item) else { return }
        switch proposal.pick {
        case .current: item.hunk == nil ? choose(whole: .keepCurrent) : choose(.current)
        case .incoming: item.hunk == nil ? choose(whole: .keepIncoming) : choose(.incoming)
        case .both: choose(.both)
        case .custom: choose(.custom, text: proposal.code ?? "")
        case .keepFile: choose(whole: .keepFile)
        case .deleteFile: choose(whole: .deleteFile)
        }
        await dismissProposal(proposal)
    }

    func dismissProposal(_ proposal: ConflictProposalView) async {
        guard let engine, let folder = conflicts.folder else { return }
        do {
            try await engine.dismissProposal(proposal.id)
        } catch {
            conflicts.said = said(error)
        }
        await readConflicts(folder)
    }

    /// Opens the editor on the conflict shown, with what's chosen for it, else both sides.
    func editChoice() {
        guard let item = conflicts.current, let hunk = item.hunk else { return }
        let chosen = conflicts.choices[hunk.fingerprint]
        let text = switch chosen?.pick {
        case .custom: chosen?.text ?? ""
        case .current: hunk.current
        case .incoming: hunk.incoming
        case .both, nil: hunk.current + hunk.incoming
        }
        conflicts.editing = ConflictEdit(fingerprint: hunk.fingerprint, path: item.file.path, text: text)
    }

    /// Takes the editor's lines as the choice for the conflict it was opened on.
    func useLines(_ edit: ConflictEdit) {
        conflicts.editing = nil
        if let item = conflicts.items.first(where: { $0.hunk?.fingerprint == edit.fingerprint }) {
            conflicts.focused = item.id
        }
        choose(.custom, text: edit.text)
    }

    /// Writes and stages the file shown, if everything in it is chosen.
    func stageConflictFile() async {
        guard let item = conflicts.current,
              let resolution = conflicts.resolutions.first(where: { $0.path == item.file.path })
        else { return }
        await runConflicts("Staged \(item.file.path).") { engine, folder in
            try await engine.stageConflicts(folder, [resolution])
            return nil
        }
    }

    /// Writes and stages everything chosen and goes on with the operation.
    func continueConflicts() async {
        let resolutions = conflicts.resolutions
        await runConflicts(nil) { engine, folder in
            try await engine.continueConflicts(folder, resolutions)
        }
    }

    func skipConflictCommit() async {
        await runConflicts(nil) { engine, folder in try await engine.skipCommit(folder) }
    }

    func abortConflicts() async {
        let what = conflicts.view.map { $0.heading.split(separator: " ").first.map(String.init) ?? $0.heading }
        await runConflicts("Gave up the \((what ?? "operation").lowercased()); the clone is as it was before it.") {
            engine, folder in
            try await engine.abortConflicts(folder)
            return nil
        }
    }

    /// Runs `work` on the clone, then reads it again: its conflicts, or once there are none, its Local Changes.
    private func runConflicts(
        _ done: String?, _ work: @escaping (Engine, String) async throws -> ConflictsStep?
    ) async {
        guard let engine, let folder = conflicts.folder, !conflicts.running else { return }
        conflicts.running = true
        defer { conflicts.running = false }
        do {
            let step = try await work(engine, folder)
            conflicts.said = switch step {
            case .done: "Finished. The branch is as the choices made it."
            case .next: "On to the next commit, which conflicts too."
            case .empty: "That commit came out empty. Skip it to go on."
            case nil: done
            }
            log("conflicts in \(folder): \(conflicts.said ?? "")")
        } catch {
            conflicts.said = said(error)
        }
        await readConflicts(folder)
        if conflicts.view == nil { await loadChanges(folder) }
    }

    func copyConflictsPrompt() {
        guard let prompt = conflicts.view?.prompt else { return }
        DiffPasteboard.put(prompt)
        conflicts.said = "Copied a prompt asking an agent to propose a resolution for each conflict. Its proposals show "
            + "here as it makes them."
    }
}

extension Engine {
    @concurrent func conflicts(_ folder: String) async throws -> ConflictsView? {
        try core.conflicts(folder: folder)
    }

    @concurrent func stageConflicts(_ folder: String, _ resolutions: [FileResolution]) async throws {
        try core.stageConflicts(folder: folder, resolutions: resolutions)
    }

    @concurrent func continueConflicts(_ folder: String, _ resolutions: [FileResolution]) async throws
        -> ConflictsStep
    {
        try core.continueConflicts(folder: folder, resolutions: resolutions, message: nil)
    }

    @concurrent func skipCommit(_ folder: String) async throws -> ConflictsStep {
        try core.skipConflictCommit(folder: folder)
    }

    @concurrent func abortConflicts(_ folder: String) async throws { try core.abortConflicts(folder: folder) }

    @concurrent func dismissProposal(_ id: Int64) async throws { try core.dismissConflictProposal(id: id) }
}

// MARK: Commands

extension AppCommands {
    /// Changes › Conflicts: shown always, and dimmed but while the open Local Changes' clone is stopped on conflicts.
    static let conflicts: [AppCommand] = {
        @MainActor func place(_ section: Int) -> MenuPlace {
            MenuPlace(spot: .changes, section: 4, submenu: "Conflicts", subsection: section)
        }
        @MainActor func on(_ context: CommandContext) -> Bool { context.model.conflicts.shown(in: context.model) }
        @MainActor func onHunk(_ context: CommandContext) -> Bool {
            on(context) && context.model.conflicts.current?.hunk != nil && !context.model.conflicts.running
        }
        @MainActor func side(whole: FilePick) -> (CommandContext) -> Bool {
            { context in
                guard on(context), let item = context.model.conflicts.current else { return false }
                return item.hunk != nil || item.file.wholePicks.contains(whole)
            }
        }
        return [
            AppCommand(id: "conflicts.next", name: "Next Conflict", place: place(0),
                       key: CommandKey("]", [.command, .control]), keywords: ["merge", "rebase"],
                       isEnabled: { on($0) }) { $0.model.conflicts.step(1) },
            AppCommand(id: "conflicts.previous", name: "Previous Conflict", place: place(0),
                       key: CommandKey("[", [.command, .control]), keywords: ["merge", "rebase"],
                       isEnabled: { on($0) }) { $0.model.conflicts.step(-1) },
            AppCommand(id: "conflicts.accept-current", name: "Keep Current", place: place(1),
                       key: CommandKey(key: .leftArrow, [.command, .option, .control]),
                       keywords: ["ours", "merge", "rebase", "conflict", "side"],
                       title: { context in context.model.conflicts.view.map { "Keep Current: \($0.currentTitle)" } },
                       isEnabled: side(whole: .keepCurrent)) { context in
                if context.model.conflicts.current?.hunk == nil {
                    context.model.choose(whole: .keepCurrent)
                } else {
                    context.model.choose(.current)
                }
            },
            AppCommand(id: "conflicts.accept-incoming", name: "Keep Incoming", place: place(1),
                       key: CommandKey(key: .rightArrow, [.command, .option, .control]),
                       keywords: ["theirs", "merge", "rebase", "conflict", "side"],
                       title: { context in context.model.conflicts.view.map { "Keep Incoming: \($0.incomingTitle)" } },
                       isEnabled: side(whole: .keepIncoming)) { context in
                if context.model.conflicts.current?.hunk == nil {
                    context.model.choose(whole: .keepIncoming)
                } else {
                    context.model.choose(.incoming)
                }
            },
            AppCommand(id: "conflicts.accept-both", name: "Keep Both", place: place(1),
                       key: CommandKey("b", [.command, .option, .control]), keywords: ["merge", "conflict"],
                       isEnabled: { onHunk($0) }) { $0.model.choose(.both) },
            AppCommand(id: "conflicts.edit", name: "Edit the Lines…", place: place(1),
                       key: CommandKey("e", [.command, .option, .control]), keywords: ["custom", "conflict", "write"],
                       isEnabled: { onHunk($0) }) { $0.model.editChoice() },
            AppCommand(id: "conflicts.keep-file", name: "Keep the File", place: place(1),
                       keywords: ["modify", "delete", "conflict"],
                       isEnabled: { context in
                           on(context) && context.model.conflicts.current?.file.wholePicks.contains(.keepFile) == true
                       }) { $0.model.choose(whole: .keepFile) },
            AppCommand(id: "conflicts.delete-file", name: "Delete the File", place: place(1),
                       keywords: ["modify", "remove", "conflict"],
                       isEnabled: { context in
                           on(context) && context.model.conflicts.current?.file.wholePicks.contains(.deleteFile) == true
                       }) { $0.model.choose(whole: .deleteFile) },
            AppCommand(id: "conflicts.clear", name: "Clear the Choice", place: place(1),
                       keywords: ["undo", "conflict"],
                       isEnabled: { context in
                           on(context) && context.model.conflicts.current.map { context.model.conflicts.isDecided($0) } == true
                       }) { $0.model.clearChoice() },
            AppCommand(id: "conflicts.apply-proposal", name: "Apply the Agent’s Resolution", place: place(2),
                       key: CommandKey("p", [.command, .option, .control]), keywords: ["agent", "proposal", "conflict"],
                       isEnabled: { context in
                           on(context) && context.model.conflicts.current
                               .flatMap { context.model.conflicts.proposal(for: $0) } != nil
                       }) { context in Task { await context.model.applyProposal() } },
            AppCommand(id: "conflicts.dismiss-proposal", name: "Dismiss the Agent’s Resolution", place: place(2),
                       keywords: ["agent", "proposal", "conflict"],
                       isEnabled: { context in
                           on(context) && context.model.conflicts.current
                               .flatMap { context.model.conflicts.proposal(for: $0) } != nil
                       }) { context in
                let model = context.model
                guard let item = model.conflicts.current, let proposal = model.conflicts.proposal(for: item) else {
                    return
                }
                Task { await model.dismissProposal(proposal) }
            },
            AppCommand(id: "conflicts.copy-prompt", name: "Copy a Prompt for the Agent", place: place(2),
                       keywords: ["agent", "ask", "proposal", "conflict"],
                       isEnabled: { on($0) }) { $0.model.copyConflictsPrompt() },
            AppCommand(id: "conflicts.stage-file", name: "Save and Stage the File", place: place(3),
                       key: CommandKey("s"), keywords: ["write", "add", "conflict"],
                       isEnabled: { context in
                           guard on(context), !context.model.conflicts.running,
                                 let item = context.model.conflicts.current else { return false }
                           return context.model.conflicts.resolutions.contains { $0.path == item.file.path }
                       }) { context in Task { await context.model.stageConflictFile() } },
            AppCommand(id: "conflicts.continue", name: "Continue", place: place(3),
                       key: CommandKey(key: .return, [.command, .option]), keywords: ["finish", "merge", "rebase", "apply"],
                       title: { $0.model.conflicts.view?.continueTitle },
                       isEnabled: { on($0) && $0.model.conflicts.ready && !$0.model.conflicts.running }) { context in
                Task { await context.model.continueConflicts() }
            },
            AppCommand(id: "conflicts.skip", name: "Skip This Commit", place: place(3),
                       keywords: ["rebase", "cherry-pick", "revert"],
                       isEnabled: { on($0) && $0.model.conflicts.view?.canSkip == true && !$0.model.conflicts.running }) {
                context in Task { await context.model.skipConflictCommit() }
            },
            AppCommand(id: "conflicts.abort", name: "Abort…", place: place(3), keywords: ["cancel", "give up", "merge"],
                       title: { context in
                           context.model.conflicts.view.flatMap { view in
                               view.canAbort ? "Abort the \(view.heading.split(separator: " ")[0])…" : nil
                           }
                       },
                       isEnabled: { on($0) && $0.model.conflicts.view?.canAbort == true && !$0.model.conflicts.running }) {
                $0.model.conflicts.confirmingAbort = true
            },
        ]
    }()
}
