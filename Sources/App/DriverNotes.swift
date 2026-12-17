import AppKit

/// The driver's steps for notes, finished (`NotesFinished.swift`, `NoteStyle.swift`): replies, edits, suggested
/// changes, Answers to review comments, House note files and how notes are set. The box under a line is written in
/// through its draft, since a hidden window's text fields take no keys; it's saved as its button saves it.
///
/// - `notes-comments <file>`: the Forge's comments on the selected pull request, as JSON (`ffi/fixtures/comments.json`),
///   kept as fetching it would keep them. Nothing is asked of a Forge.
/// - `notes-select <note|comment> <n>`: selects the `n`th note (as `changes.notes` has them) or review comment in the
///   diff, as a click would, giving the diff the keys.
/// - `notes-run <command id>`: runs a command as its menu item does.
/// - `notes-type <words>`, `notes-code <code>` (suggesting it, `\n` between lines), `notes-save`, `notes-cancel`: the
///   box open under a line.
/// - `notes-style <italic|ink> <on|off>`, `notes-style <font> <app|code|serif|family>`, `notes-style size
///   <smaller|same|larger>`: as Settings › Reviewing › Notes sets it.
/// - `expect-notes-composer <line|reply|edit|answer|none> [suggesting]`, `expect-notes-body <n> <words>`,
///   `expect-notes-is <n> <reply|answer|suggestion|edited|posted|draft>…`, `expect-notes-marks <kinds>` (what's under
///   the lines, in order: `comment`, `answer`, `note`, `reply`, `house`, `stop`), `expect-notes-review <words>` (in
///   a comment of the review the promoted notes make), `expect-notes-style <words>`, `expect-notes-title <id> <title>`
///   (a command's title in its menu now).
extension Driver.Probe {
    func notesStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let words = rest.split(separator: " ", maxSplits: 1).map(String.init)
        let diff = notesController(in: window)
        switch word {
        case "notes-comments":
            guard let pull = model.pull, let engine = model.engine,
                  let json = try? String(contentsOfFile: rest, encoding: .utf8)
            else { return fail("notes-comments wants a pull request selected and a file") }
            do {
                let kept = try await engine.keepConversation(pull.key, activity: pull.activity, comments: json)
                say("kept \(kept) comments")
            } catch {
                return fail("comments not kept: \(error)")
            }
            await model.reloadMarks()
        case "notes-select":
            guard words.count == 2, let n = Int(words[1]), let diff, let changes = model.changes else {
                return fail("notes-select wants note or comment and a number, with changes shown")
            }
            let row: Int?
            if words[0] == "note" {
                guard changes.notes.indices.contains(n - 1) else { return fail("no note \(n)") }
                let id = changes.notes[n - 1].id
                row = diff.rows.firstIndex { if case .note(let note) = $0 { note.id == id } else { false } }
            } else {
                guard changes.comments.indices.contains(n - 1) else { return fail("no comment \(n)") }
                let wanted = changes.comments[n - 1]
                row = diff.rows.firstIndex { if case .comment(let comment) = $0 { comment == wanted } else { false } }
            }
            guard let row else { return fail("\(rest) isn't on the diff") }
            diff.table.selectRowIndexes([row], byExtendingSelection: false)
            window.makeFirstResponder(diff.table)
        case "notes-run":
            guard AppCommands.command(rest)?.isEnabled(CommandContext(model: model)) == true else {
                return fail("\(rest) can't run now")
            }
            AppCommands.run(rest, model)
        case "notes-type":
            guard let draft = diff?.composerDraft else { return fail("no box open") }
            draft.text = rest
        case "notes-code":
            guard let draft = diff?.composerDraft else { return fail("no box open") }
            draft.suggesting = true
            draft.suggestion = rest.replacingOccurrences(of: "\\n", with: "\n")
        case "notes-save":
            guard let diff, diff.composerDraft != nil else { return fail("no box open") }
            let was = model.changes?.version
            diff.saveComposer()
            for _ in 0..<100 where model.changes?.version == was && model.reviewing.problem == nil {
                try? await Task.sleep(for: .milliseconds(50))
            }
        case "notes-cancel":
            diff?.closeComposer()
        case "notes-style":
            guard words.count == 2 else { return fail("notes-style wants what and how") }
            await model.loadNoteStyle()
            var style = model.noting.style
            switch words[0] {
            case "italic": style.italic = words[1] == "on"
            case "ink": style.inInk = words[1] == "on"
            case "font": style.font = words[1]
            case "size":
                style.size = switch words[1] {
                case "smaller": .smaller
                case "larger": .larger
                default: .same
                }
            default: return fail("no style \(words[0])")
            }
            await model.setNoteStyle(style)
        case "expect-notes-composer":
            let draft = diff?.composerDraft
            let has: String = switch draft?.target {
            case nil: "none"
            case .line?: "line"
            case .reply?: "reply"
            case .edit?: "edit"
            case .answer?: "answer"
            }
            let said = has + (draft?.suggesting == true ? " suggesting" : "")
            check(said == rest, "box \(said), expected \(rest)")
        case "expect-notes-body":
            guard let n = words.first.flatMap(Int.init), let notes = model.changes?.notes, notes.indices.contains(n - 1)
            else { return fail("no note \(words.first ?? "")") }
            let body = notes[n - 1].body
            check(body.contains(words.count > 1 ? words[1] : ""), "note \(n) says \(body), expected \(rest)")
        case "expect-notes-is":
            guard let n = words.first.flatMap(Int.init), let notes = model.changes?.notes, notes.indices.contains(n - 1)
            else { return fail("no note \(words.first ?? "")") }
            let note = notes[n - 1]
            var has: [String] = []
            if note.replyTo != nil { has.append("reply") }
            if note.answers != nil { has.append("answer") }
            if note.suggestion != nil { has.append("suggestion") }
            if note.edited { has.append("edited") }
            has.append(note.posted ? "posted" : "draft")
            let wanted = words.count > 1 ? words[1].split(separator: " ").map(String.init) : []
            check(wanted.allSatisfy(has.contains), "note \(n) is \(has.joined(separator: " ")), expected \(words[1])")
        case "expect-notes-marks":
            let kinds = (diff?.rows ?? []).compactMap { row -> String? in
                switch row {
                case .note(let note): note.answers != nil ? "answer" : note.replyTo != nil ? "reply" : "note"
                case .comment: "comment"
                case .house: "house"
                case .stop: "stop"
                default: nil
                }
            }.joined(separator: " ")
            check(kinds == rest, "marks \(kinds), expected \(rest)")
        case "expect-notes-review":
            switch await model.draft(summary: "Driven.", verdict: .comment) {
            case .success(let draft):
                let bodies = draft.comments.map(\.body).joined(separator: "\n---\n")
                check(bodies.contains(rest.replacingOccurrences(of: "\\n", with: "\n")),
                      "review comments \(bodies), expected \(rest)")
            case .failure(let error): check(false, "no draft: \(error)")
            case nil: check(false, "no changes to draft a review of")
            }
        case "expect-notes-title":
            guard words.count == 2, let command = AppCommands.command(words[0]) else {
                return fail("expect-notes-title <id> <title>")
            }
            let title = command.title(CommandContext(model: model)) ?? command.name
            check(title == words[1], "\(words[0]) is titled \(title), expected \(words[1])")
        case "expect-notes-style":
            let style = model.noting.style
            let said = "\(style.italic ? "italic" : "upright") \(style.font) \(style.size) \(style.inInk ? "ink" : "plain")"
            check(said.contains(rest), "style \(said), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        // The diff makes its rows as SwiftUI next draws it.
        try? await Task.sleep(for: .seconds(0.3))
        return true
    }

    private func notesController(in window: NSWindow) -> DiffController? {
        func find(_ view: NSView) -> DiffTable? {
            if let table = view as? DiffTable { return table }
            for subview in view.subviews {
                if let table = find(subview) { return table }
            }
            return nil
        }
        return window.contentView.flatMap(find)?.delegate as? DiffController
    }
}
