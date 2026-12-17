import AppKit
import SwiftUI

/// The kinds of thing shown on the diff's lines, each of which View › On the Diff hides or shows.
enum DiffLayer: String, CaseIterable, Hashable {
    /// Notes, yours and the agent's.
    case notes
    /// The Forge's review comments.
    case forge
    /// House notes, the team's.
    case house
    /// The tour's stop last gone to, pinned under its lines.
    case tour

    var title: String {
        switch self {
        case .notes: "Notes"
        case .forge: "The Forge’s Comments"
        case .house: "House Notes"
        case .tour: "The Tour"
        }
    }
}

/// How the open changes are shown beyond their patch: with whole files once a clone gave them, and only what's new
/// since they were last looked at.
struct ChangesLook {
    /// The patch shown, widened to whole files read from a clone, once that's been done.
    var wide: String?
    /// The head commit the pull request's changes were last looked at, when there have been new commits since.
    var since: String?
    /// What's new since then, while only that's shown.
    var sincePatch: String?
    /// What asking for what's new came to, said over the diff.
    var said: String?
}

/// A tour's stop pinned under its lines on the diff: the one last gone to from the tour.
struct PinnedStop: Equatable {
    var number: Int
    var path: String
    var line: UInt32?
    var oldSide: Bool
    var title: String
    var body: String
}

/// What the diff's rows are made from beyond the changes themselves. A change to any of it makes them again.
struct RowsLook: Equatable {
    var split = false
    /// Folds the unchanged lines away from the changes, once the files are whole.
    var folds = false
    var wholeFiles = false
    var hidden: Set<DiffLayer> = []
    var pinned: PinnedStop?
    /// Whether notes on removed lines are placed: not while only what's new is shown, whose old side is the commit
    /// last looked at rather than the base the notes were written against.
    var oldSideMarks = true
    /// The text size, as a share of the standard (`Shell.swift`).
    var textScale: CGFloat = 1
    /// How notes' words are set, which their rows are measured by.
    var noteStyle = NoteStyle(italic: true, font: "app", size: .same, inInk: false)
}

/// Where a driven run may read clones, and the head it gives the selected pull request, in place of its Forge's. With
/// none set, a driven run reads no clone of Sam's for a pull request, so other drives' rows stay as they are.
@MainActor enum DrivenLook {
    static var clones: [String]?
    static var head: String?
}

extension AppModel {
    /// The patch the diff is made from: what's new, while only that's shown, else the whole of the changes. The
    /// subject keeps the whole patch, which notes, Viewed files and the review are kept against.
    var displayedPatch: String? {
        guard let changes else { return nil }
        return changes.look.sincePatch ?? changes.subject.patch
    }

    /// What the diff's rows are made with now.
    var rowsLook: RowsLook {
        RowsLook(split: diff.split, folds: changes?.look.wide != nil, wholeFiles: diff.wholeFiles,
                 hidden: diff.hidden, pinned: diff.pinned, oldSideMarks: changes?.look.sincePatch == nil,
                 textScale: NativeState.shared.stored.textSize, noteStyle: noting.style)
    }

    /// Parses what's shown again, composing every way it's shown: what's new or everything, whole files or not, and
    /// whitespace hidden or not. Nothing is asked of git or the Forge.
    func redisplay() async {
        guard let engine, let current = changes else { return }
        let patch = current.look.wide ?? current.look.sincePatch ?? current.subject.patch
        let files = sortedByFolder(await engine.parse(patch))
        guard changes?.subject.key == current.subject.key, changes?.look.wide == current.look.wide,
              changes?.look.sincePatch == current.look.sincePatch else { return }
        loads += 1
        changes?.files = files
        changes?.version = loads
    }

    /// Once changes show: notes that a pull request's have been looked at, keeping what was new since the last look,
    /// and reads the whole files around them.
    func lookAfterShowing(kept: ChangesLook?) async {
        guard let engine, let subject = changes?.subject else { return }
        if let key = subject.pull {
            // Shown again at the same head, the last look is still the one before this run's first.
            let asked = "\(key)@\(subject.head)"
            let look = diff.lastLooks[asked] ?? Task { try? await engine.seeChanges(key, head: subject.head) }
            diff.lastLooks[asked] = look
            let seen = await look.value
            guard changes?.subject == subject else { return }
            changes?.look.since = kept?.since ?? seen.flatMap { $0 == subject.head ? nil : $0 }
        }
        diff.reset(for: subject.key)
        // On its own, so the changes count as shown, and the diff paints, before a clone is looked for and read.
        Task { await widen() }
    }

    /// Widens the files shown to the whole of each, read from a clone with nothing fetched: Local Changes' own folder,
    /// or a clone of yours with the pull request's head commit. The diff shows as it came first, then whole.
    func widen() async {
        guard let engine, let current = changes, current.look.wide == nil else { return }
        let source = current.look.sincePatch ?? current.subject.patch
        let reading = "\(current.subject.key)@\(current.subject.head)\(current.look.sincePatch == nil ? "" : " since")"
        guard diff.widening != reading else { return }
        diff.widening = reading
        defer { if diff.widening == reading { diff.widening = nil } }
        let started = ContinuousClock.now
        let wide: String?
        if let folder = current.subject.folder {
            wide = await engine.widenLocal(source, folder: folder)
        } else if let folders = cloneFolders {
            wide = await engine.widenPull(current.subject.repo, head: current.subject.head, patch: source,
                                          folders: folders)
        } else {
            return
        }
        guard let wide else { return }
        let files = sortedByFolder(await engine.parse(wide))
        guard let now = changes, now.subject == current.subject, now.look.sincePatch == current.look.sincePatch
        else { return }
        loads += 1
        changes?.look.wide = wide
        changes?.files = files
        changes?.version = loads
        let lines = files.reduce(0) { $0 + $1.lines.count }
        log("whole files read and parsed, \(lines) rows, in \(started.duration(to: .now))")
    }

    /// Where clones are looked for: Settings' folders (`nil` to the engine), or in a driven run only those it was
    /// given, and with none, no clone at all.
    private var cloneFolders: [String]?? {
        if Driver.isDriving { return DrivenLook.clones.map { .some($0) } }
        return .some(nil)
    }

    /// Shows only what's changed since the pull request's changes were last looked at, or everything again. What's
    /// new is compared in a clone that has both commits, or else asked of the Forge.
    func toggleSince() async {
        guard let engine, let current = changes else { return }
        guard let base = current.look.since, let key = current.subject.pull else {
            let nothing = "Nothing’s new since you last looked at these changes."
            changes?.look.said = nothing
            // Said for a moment, as there's nothing to do about it.
            try? await Task.sleep(for: .seconds(4))
            if changes?.look.said == nothing { changes?.look.said = nil }
            return
        }
        if current.look.sincePatch != nil {
            changes?.look.sincePatch = nil
            changes?.look.wide = nil
            changes?.look.said = nil
            await redisplay()
            await widen()
            return
        }
        changes?.look.said = "Asking for what’s new…"
        var patch: String?
        if let folders = cloneFolders {
            patch = await engine.compareInClone(current.subject.repo, base: base, head: current.subject.head,
                                                folders: folders)
        }
        if patch == nil {
            if Driver.refusesForge {
                changes?.look.said = "A driven run never asks the Forge, and no clone has both commits."
                return
            }
            do {
                patch = try await engine.compareOnForge(key, base: base, head: current.subject.head)
            } catch {
                if changes?.subject == current.subject { changes?.look.said = said(error) }
                return
            }
        }
        guard let patch, changes?.subject == current.subject else { return }
        changes?.look.sincePatch = patch
        changes?.look.wide = nil
        changes?.look.said = nil
        await redisplay()
        await widen()
    }

    /// Hides or shows a kind on the diff. A note hidden can't stay selected, or the Changes menu would act on it.
    func toggle(_ layer: DiffLayer) {
        if diff.hidden.remove(layer) != nil { return }
        diff.hidden.insert(layer)
        if let note = selectedNote, layer == (note.kind == .house ? .house : .notes) {
            reviewing.selectedNote = nil
        }
    }

    /// Pins `stop` of the tour under its lines, as going to it from the tour does.
    func pin(_ stop: TourStop) {
        let number = (changes?.tour?.stops.firstIndex { $0.path == stop.path && $0.line == stop.line
            && $0.title == stop.title } ?? 0) + 1
        diff.pinned = PinnedStop(number: number, path: stop.path, line: stop.line, oldSide: stop.oldSide,
                                 title: stop.title, body: stop.body)
    }
}

/// The commit a pull request's changes were last looked at, shortened as git does.
func shortCommit(_ commit: String) -> String { String(commit.prefix(7)) }

/// Over the diff when there's news: new commits since you last looked, and a button to show only what they change.
struct SinceBar: View {
    @Bindable var model: AppModel

    var body: some View {
        if let look = model.changes?.look, look.since != nil || look.said != nil {
            HStack(spacing: 10) {
                Image(systemName: "sparkle").foregroundStyle(.tint)
                Text(words(look)).font(.callout).lineLimit(2)
                Spacer()
                if look.since != nil {
                    Button(look.sincePatch == nil ? "Show Only What’s New" : "Show Everything") {
                        AppCommands.run("diff.since", model)
                    }
                    .controlSize(.small)
                    .help("Show only what’s new since you last looked, or everything (⌃⌘N, or ⇧S in the diff)")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(.bar)
            .overlay(alignment: .bottom) { Divider() }
        }
    }

    private func words(_ look: ChangesLook) -> String {
        if let said = look.said { return said }
        guard let since = look.since else { return "" }
        return look.sincePatch != nil
            ? "Only what’s new since \(shortCommit(since)), when you last looked."
            : "New commits since you last looked, at \(shortCommit(since))."
    }
}

/// The generated `widenLocal`, by another name, since the engine's own method is called that.
private func wholeFromDisk(_ patch: String, _ folder: String) -> String? { widenLocal(patch: patch, folder: folder) }

extension Engine {
    @concurrent func seeChanges(_ key: String, head: String) async throws -> String? {
        try core.seeChanges(key: key, head: head)
    }

    @concurrent func widenLocal(_ patch: String, folder: String) async -> String? {
        wholeFromDisk(patch, folder)
    }

    @concurrent func widenPull(_ repo: String, head: String, patch: String, folders: [String]?) async -> String? {
        core.widenPull(repo: repo, head: head, patch: patch, folders: folders)
    }

    @concurrent func compareInClone(_ repo: String, base: String, head: String, folders: [String]?) async -> String? {
        core.compareInClone(repo: repo, base: base, head: head, folders: folders)
    }

    /// Asks the Forge. Only `AppModel.toggleSince` calls it, and never in a driven run.
    @concurrent func compareOnForge(_ key: String, base: String, head: String) async throws -> String {
        try core.compareOnForge(key: key, base: base, head: head)
    }
}
