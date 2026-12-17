import AppKit
import SwiftUI

/// The changes as one AppKit table: only the rows on screen have views, and a line draws itself, so a diff of tens of
/// thousands of lines scrolls like a short one. Notes and the box for writing one are rows under their lines.
struct DiffView: NSViewRepresentable {
    let changes: Changes
    @Binding var jumpToFile: String?
    @Binding var jumpToLine: LinePlace?
    /// Counts the Changes menu's Add Note, which opens the box under the selected line.
    var composeRequests = 0
    /// Counts the View menu's moves through the diff, and says the last one asked.
    var moves = 0
    var move = DiffMove.nextChange
    let addNote: (_ path: String, _ line: DiffLine, _ ink: NoteInk, _ body: String) -> Void
    /// Says what's selected: a note, and the file it's in.
    var selected: (_ note: Int64?, _ file: String?) -> Void = { _, _ in }
    var act: (_ action: NoteAction, _ note: DiffNote) -> Void = { _, _ in }
    var toggleViewed: (_ path: String) -> Void = { _ in }
    /// Side by side, folds, the kinds hidden and the pinned stop (`DiffLook.swift`).
    var look = RowsLook()
    /// ⇧S in the diff: only what's new since the last look, or everything.
    var toggleSince: () -> Void = {}
    /// Replies, edits, suggestions and Answers (`NotesFinished.swift`).
    var notes = NotesWiring()
    /// Asks the Agent to explain the selected code, optionally with a specific profile.
    var explain: (_ text: String, _ path: String?, _ lines: ClosedRange<UInt32>?, _ profile: NativeState.AgentProfile?) -> Void = { _, _, _, _ in }

    func makeCoordinator() -> DiffController {
        let controller = DiffController()
        // A new view starts from the moves already asked of an earlier one, rather than making the last one again.
        controller.moves = moves
        controller.composeRequests = composeRequests
        controller.composeAsks = notes.asks
        return controller
    }

    func makeNSView(context: Context) -> NSScrollView { context.coordinator.scrollView }

    func updateNSView(_ view: NSScrollView, context: Context) {
        let controller = context.coordinator
        controller.addNote = addNote
        controller.selected = selected
        controller.act = act
        controller.toggleViewed = toggleViewed
        controller.toggleSince = toggleSince
        controller.notes = notes
        controller.explain = explain
        controller.show(changes, look: look)
        if composeRequests != controller.composeRequests {
            controller.composeRequests = composeRequests
            controller.compose(at: controller.selectedLineRow)
        }
        if notes.asks != controller.composeAsks {
            controller.composeAsks = notes.asks
            controller.compose(notes.ask, suggesting: notes.suggesting)
        }
        if moves != controller.moves {
            controller.moves = moves
            controller.go(move)
        }
        if let path = jumpToFile {
            controller.jump(to: path)
            // Choosing the same file again should go there again.
            DispatchQueue.main.async { jumpToFile = nil }
        }
        if let place = jumpToLine {
            controller.jump(to: place)
            DispatchQueue.main.async { jumpToLine = nil }
        }
    }
}

enum DiffRow {
    /// A file's heading; a Viewed file is folded to it.
    case file(DiffFile, viewed: Bool)
    case line(path: String, DiffLine)
    /// Side by side: a removed line beside the added one it became, or an unchanged line on both sides.
    case pair(path: String, old: DiffLine?, new: DiffLine?)
    /// Unchanged lines of a whole file folded away from the changes (`DiffRows.swift`).
    case fold(path: String, [DiffLine])
    case note(DiffNote)
    case comment(ForgeComment)
    /// The tour's stop last gone to, under its lines.
    case stop(PinnedStop)
    /// A House note file from the repository, under the lines its code is on, or under its file's heading.
    case house(HouseFile)
    case composer(path: String, DiffLine)

    var path: String? {
        switch self {
        case .file(let file, _): file.path
        case .line(let path, _), .composer(let path, _), .pair(let path, _, _), .fold(let path, _): path
        case .note(let note): note.path
        case .comment(let comment): comment.path
        case .stop(let stop): stop.path
        case .house(let file): file.path
        }
    }
}

/// What can be done to a note from the diff's menu and keys, and the Changes menu.
enum NoteAction {
    case resolve, promote, delete
    case ink(NoteInk)
    /// Open the box for a reply, or for the note's words again.
    case reply, edit
    /// Propose a House note as a file in the repository.
    case propose
}

@MainActor enum Metrics {
    /// The text size (View › Bigger Text, `Shell.swift`), which the rows are made with; the rest follow it.
    private(set) static var scale: CGFloat = 1
    private(set) static var font = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
    private(set) static var bold = NSFont.monospacedSystemFont(ofSize: 12, weight: .bold)
    private(set) static var character = ("0" as NSString).size(withAttributes: [.font: font]).width
    private(set) static var line: CGFloat = 18
    private(set) static var file: CGFloat = 34
    private(set) static var gutter: CGFloat = 96
    /// Side by side, each half's gutter holds one number and the mark.
    private(set) static var splitGutter: CGFloat = 60
    private(set) static var fold: CGFloat = 24

    /// Sizes the code and its rows for the text size `scale`, before rows are made with it.
    static func use(scale: CGFloat) {
        guard scale != self.scale else { return }
        self.scale = scale
        font = NSFont.monospacedSystemFont(ofSize: (12 * scale).rounded(), weight: .regular)
        bold = NSFont.monospacedSystemFont(ofSize: (12 * scale).rounded(), weight: .bold)
        character = ("0" as NSString).size(withAttributes: [.font: font]).width
        line = (18 * scale).rounded()
        file = (34 * scale).rounded()
        gutter = (96 * scale).rounded()
        splitGutter = (60 * scale).rounded()
        fold = (24 * scale).rounded()
    }
    static let noteWidth: CGFloat = 620
    static let composer: CGFloat = 146
    /// The box's extra height while it suggests a change, for the code.
    static let suggestion: CGFloat = 104
    /// The least the box for a note needs across: its ink picker and its buttons.
    static let composerWidth: CGFloat = 560
}

@MainActor final class DiffController: NSObject, NSTableViewDataSource, NSTableViewDelegate, NSMenuDelegate {
    let scrollView = NSScrollView()
    let table = DiffTable()
    private let column = NSTableColumn(identifier: .init("diff"))
    private(set) var rows: [DiffRow] = []
    private var shown: (key: String, version: Int, look: RowsLook)?
    private var contentWidth: CGFloat = 0
    /// How the rows were made: side by side or not.
    private(set) var look = RowsLook()
    /// Side by side, each half's width.
    private(set) var half: CGFloat = 0
    /// The side text is being selected on, and a note written on, side by side.
    var textSide = DiffSide.new
    /// Lines unfolded by a click, which stay so as the rows are made again.
    private var unfolded = Set<LineKey>()
    /// The box a note is being written in, kept while it's open so what's typed survives the rows being made again.
    private var composerView: NSView?
    /// What's typed in that box, and what it's for.
    private(set) var composerDraft: ComposerDraft?
    var composeRequests = 0
    /// Counts asks for the box's other targets: a reply, an edit, an Answer.
    var composeAsks = 0
    var notes = NotesWiring()
    var moves = 0
    /// The text selected across lines (`DiffSelection.swift`), and the drag making it.
    var textSelection: TextSelection?
    let selectionBar = SelectionBarHost()
    var dragging = false
    var lastDrag: NSEvent?
    var scrollTimer: Timer?
    var addNote: (String, DiffLine, NoteInk, String) -> Void = { _, _, _, _ in }
    var selected: (Int64?, String?) -> Void = { _, _ in }
    var act: (NoteAction, DiffNote) -> Void = { _, _ in }
    var toggleViewed: (String) -> Void = { _ in }
    var toggleSince: () -> Void = {}
    var explain: (String, String?, ClosedRange<UInt32>?, NativeState.AgentProfile?) -> Void = { _, _, _, _ in }

    override init() {
        super.init()
        column.resizingMask = []
        table.addTableColumn(column)
        table.headerView = nil
        table.intercellSpacing = .zero
        table.style = .plain
        table.allowsMultipleSelection = true
        table.backgroundColor = RedPenTheme.nsCanvasBg
        table.columnAutoresizingStyle = .noColumnAutoresizing
        table.dataSource = self
        table.delegate = self
        table.target = self
        table.action = #selector(rowClicked)
        table.doubleAction = #selector(noteClicked)
        table.noteOnSelection = { [weak self] in
            guard let self else { return }
            compose(at: table.selectedRow)
        }
        table.deleteSelection = { [weak self] in
            guard let self, let note = note(at: table.selectedRow) else { return }
            act(.delete, note)
        }
        // r and ⇧E, as in the GPUI app: a reply to the selected note, or an Answer to the selected comment; the note's
        // words again.
        table.reply = { [weak self] in
            guard let self else { return }
            if let note = note(at: table.selectedRow) {
                compose(.reply(note))
            } else if case .comment(let comment)? = rows[safe: table.selectedRow], notes.canSuggest,
                      comment.id != nil {
                compose(.answer(comment))
            }
        }
        table.edit = { [weak self] in
            guard let self, let note = note(at: table.selectedRow), !note.posted else { return }
            compose(.edit(note))
        }
        table.copyLines = { [weak self] in self?.copyText() }
        table.selectAllLines = { [weak self] in self?.selectAllText() }
        table.move = { [weak self] move in self?.go(move) }
        table.since = { [weak self] in self?.toggleSince() }
        table.clearText = { [weak self] in
            guard let self, textSelection != nil else { return false }
            selectText(nil)
            return true
        }
        table.mouseDownText = { [weak self] point, clicks, extending in
            self?.textMouseDown(at: point, clicks: clicks, extending: extending) ?? false
        }
        table.mouseDraggedText = { [weak self] event in self?.textMouseDragged(event) }
        table.mouseUpText = { [weak self] in self?.textMouseUp() }
        let menu = NSMenu()
        // Items are enabled as they're made, for what was clicked.
        menu.autoenablesItems = false
        menu.delegate = self
        table.menu = menu
        scrollView.documentView = table
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        // Notes wrap to the width there is, so their rows are measured again when it changes.
        scrollView.contentView.postsFrameChangedNotifications = true
        NotificationCenter.default.addObserver(
            self, selector: #selector(resized), name: NSView.frameDidChangeNotification, object: scrollView.contentView)
    }

    @objc private func resized() {
        if look.split { fitColumn() }
        let cards = IndexSet(rows.indices.filter {
            switch rows[$0] {
            case .note, .comment, .stop, .house: true
            default: false
            }
        })
        if !cards.isEmpty { table.noteHeightOfRows(withIndexesChanged: cards) }
    }

    /// The column as wide as the longest line, or the view; side by side, each half fills half the view so both sides
    /// stay visible together.
    private func fitColumn() {
        let visible = scrollView.contentSize.width
        if look.split {
            half = max(200, (visible / 2).rounded(.down))
            column.width = max(visible, half * 2)
            for row in Range(table.rows(in: table.visibleRect)) ?? 0..<0 {
                if let cell = table.view(atColumn: 0, row: row, makeIfNecessary: false) as? LineCell {
                    cell.half = half
                }
            }
        } else {
            column.width = max(contentWidth, visible)
        }
    }

    func show(_ changes: Changes, look: RowsLook) {
        let key = changes.subject.key
        if let shown, shown.key == key, shown.version == changes.version, shown.look == look { return }
        let started = ContinuousClock.now
        let samePlace = shown?.key == key
        if !samePlace { unfolded = [] }
        // Where the reader is, by line rather than by point, since folds and pairs move the lines up or down.
        let origin = scrollView.contentView.bounds.origin
        let top = samePlace ? topLine() : nil
        let selectedNote = note(at: table.selectedRow)?.id
        let selectedLine = samePlace ? lineKey(at: table.selectedRow) : nil
        let composing = samePlace ? composingOn() : nil
        if composing == nil {
            composerView = nil
            composerDraft = nil
        }
        shown = (key, changes.version, look)
        self.look = look
        Metrics.use(scale: look.textScale)
        // The rows are made again, so a selection's row numbers would point at other lines.
        textSelection = nil
        let made = DiffRows.make(changes, look: look, unfolded: unfolded)
        let madeIn = started.duration(to: .now)
        rows = made.rows
        if let composing, let at = rows.firstIndex(where: { $0.holds(composing.key) }) {
            rows.insert(.composer(path: composing.key.path, composing.line), at: afterMarks(at))
        } else {
            composerView = nil
            composerDraft = nil
        }
        contentWidth = Metrics.gutter + CGFloat(made.longest + 4) * Metrics.character
        fitColumn()
        table.reloadData()
        if samePlace {
            if let top, let row = rows.firstIndex(where: { $0.holds(top.key) }) {
                let y = table.rect(ofRow: row).minY - top.offset
                scrollView.contentView.scroll(to: NSPoint(x: origin.x, y: max(0, y)))
                scrollView.reflectScrolledClipView(scrollView.contentView)
            } else {
                scrollView.contentView.scroll(to: origin)
            }
            // The note acted on stays selected, so the next action from the keys or the menu is on it too.
            if let selectedNote, let row = rows.firstIndex(where: {
                if case .note(let note) = $0 { note.id == selectedNote } else { false }
            }) {
                table.selectRowIndexes([row], byExtendingSelection: false)
            } else if let selectedLine, let row = rows.firstIndex(where: { $0.holds(selectedLine) }) {
                table.selectRowIndexes([row], byExtendingSelection: false)
            }
        } else {
            table.scrollRowToVisible(0)
        }
        let laidOut = started.duration(to: .now)
        DispatchQueue.main.async {
            let took = started.duration(to: .now)
            FileHandle.standardError.write(Data(("table of \(self.rows.count) rows shown in \(took) "
                + "(rows made in \(madeIn), laid out by \(laidOut))\n").utf8))
        }
    }

    /// The first line on screen, and how far its top is below the view's.
    private func topLine() -> (key: LineKey, offset: CGFloat)? {
        let visible = scrollView.contentView.bounds
        let first = table.rows(in: visible).location
        guard first >= 0 else { return nil }
        for row in first..<min(rows.count, first + 60) {
            if let key = lineKey(at: row) { return (key, table.rect(ofRow: row).minY - visible.minY) }
        }
        return nil
    }

    /// The line at `row`, by its numbers; side by side, the one on the side being read.
    func lineKey(at row: Int) -> LineKey? {
        guard let path = rows[safe: row]?.path, let line = rows[safe: row]?.line(on: textSide), line.kind != .hunk
        else { return nil }
        return LineKey(path, line)
    }

    /// The line a note is being written on, if one is.
    private func composingOn() -> (key: LineKey, line: DiffLine)? {
        for row in rows {
            if case .composer(let path, let line) = row { return (LineKey(path, line), line) }
        }
        return nil
    }

    func jump(to path: String) {
        guard let row = rows.firstIndex(where: { if case .file(let file, _) = $0 { file.path == path } else { false } })
        else { return }
        let top = table.rect(ofRow: row).minY - scrollView.contentInsets.top
        scrollView.contentView.scroll(to: NSPoint(x: 0, y: top))
        scrollView.reflectScrolledClipView(scrollView.contentView)
    }

    /// Selects a line and puts it a third of the way down the view, so what leads up to it shows too.
    func jump(to place: LinePlace) {
        guard let row = row(of: place.path, place.line, oldSide: place.oldSide) else { return jump(to: place.path) }
        table.selectRowIndexes([row], byExtendingSelection: false)
        let visible = scrollView.contentView.bounds.height
        let top = max(0, table.rect(ofRow: row).minY - visible / 3)
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0.25
            scrollView.contentView.animator().setBoundsOrigin(NSPoint(x: 0, y: top))
        }
        scrollView.reflectScrolledClipView(scrollView.contentView)
        table.window?.makeFirstResponder(table)
    }

    /// The row of the line selected, for Add Note from the menu.
    var selectedLineRow: Int {
        table.selectedRowIndexes.first { rows[$0].line(on: textSide) != nil } ?? -1
    }

    /// The row holding line `number` of `path`, on the old side or the new, a removed line's old number being on the
    /// old side alone. Side by side, it's the side text is selected and notes written on from then.
    func row(of path: String, _ number: UInt32, oldSide: Bool) -> Int? {
        let matches = { (line: DiffLine?) -> Bool in
            guard let line, line.kind != .hunk else { return false }
            return (oldSide ? line.old : line.new) == number && (oldSide ? line.new == nil : true)
        }
        let found = rows.firstIndex {
            switch $0 {
            case .line(let at, let line): at == path && matches(line)
            case .pair(let at, let old, let new): at == path && (matches(old) || matches(new))
            default: false
            }
        }
        if found != nil, look.split { textSide = oldSide ? .old : .new }
        return found
    }

    func note(at row: Int) -> DiffNote? {
        guard rows.indices.contains(row), case .note(let note) = rows[row] else { return nil }
        return note
    }

    /// Opens the box for a note under the line at `row`.
    func compose(at row: Int) {
        if case .fold = rows[safe: row] { return unfold(row) }
        guard let path = rows[safe: row]?.path, let line = rows[safe: row]?.line(on: textSide), line.kind != .hunk
        else { return }
        // While only what's new shows, a removed line's number counts from the commit last looked at, not the base the
        // notes are kept against, and such a note wouldn't be shown; so none is written there.
        guard look.oldSideMarks || line.new != nil else { return NSSound.beep() }
        closeComposer()
        let key = LineKey(path, line)
        guard let at = rows.firstIndex(where: { $0.holds(key) }) else { return }
        openComposer(path: path, line: line, under: at, for: .line)
    }

    /// Opens the box for a reply to a note, its words again, or an Answer to a review comment, under the line it's on
    /// and below what's on that line.
    func compose(_ target: ComposeTarget, suggesting: Bool = false) {
        if target == .line {
            compose(at: selectedLineRow)
            // Suggest a Change opens it suggesting, as tall as the code needs.
            if suggesting, let draft = composerDraft, draft.target == .line {
                draft.suggesting = true
                composerResized()
            }
            return
        }
        closeComposer()
        let found = rows.firstIndex { row in
            switch (row, target) {
            case (.note(let note), .reply(let wanted)), (.note(let note), .edit(let wanted)): note.id == wanted.id
            case (.comment(let comment), .answer(let wanted)): comment == wanted
            default: false
            }
        }
        let oldSide = switch target {
        case .reply(let note), .edit(let note): note.oldSide
        case .answer(let comment): comment.oldSide
        case .line: false
        }
        guard let found, let lineRow = (0..<found).last(where: { rows[$0].line(on: oldSide ? .old : .new) != nil }),
              let path = rows[lineRow].path, let line = rows[lineRow].line(on: oldSide ? .old : .new)
        else { return NSSound.beep() }
        openComposer(path: path, line: line, under: lineRow, for: target)
    }

    private func openComposer(path: String, line: DiffLine, under lineRow: Int, for target: ComposeTarget) {
        let at = afterMarks(lineRow)
        composerDraft = ComposerDraft(target: target, code: line.text)
        rows.insert(.composer(path: path, line), at: at)
        shiftSelection(from: at, by: 1)
        table.insertRows(at: [at], withAnimation: .slideDown)
        table.scrollRowToVisible(at)
    }

    /// The row after `lineRow`'s line and everything under it: where the box for a note on it goes.
    private func afterMarks(_ lineRow: Int) -> Int {
        var at = lineRow + 1
        while at < rows.count, isMark(at) { at += 1 }
        return at
    }

    /// Keeps what the box says, as its target wants, and closes it.
    func saveComposer() {
        guard let draft = composerDraft, draft.canSave,
              case .composer(let path, let line)? = rows.first(where: { if case .composer = $0 { true } else { false } })
        else { return }
        closeComposer()
        if draft.target == .line && !draft.suggesting {
            addNote(path, line, draft.ink, draft.text)
        } else {
            notes.save(path, line, draft)
        }
    }

    /// The box grew or shrank, as it does showing the code of a suggestion.
    private func composerResized() {
        guard let at = rows.firstIndex(where: { if case .composer = $0 { true } else { false } }) else { return }
        table.noteHeightOfRows(withIndexesChanged: [at])
    }

    func closeComposer() {
        guard let at = rows.firstIndex(where: { if case .composer = $0 { true } else { false } }) else { return }
        rows.remove(at: at)
        composerView = nil
        composerDraft = nil
        shiftSelection(from: at + 1, by: -1)
        table.removeRows(at: [at], withAnimation: .slideUp)
        table.window?.makeFirstResponder(table)
        // The box's text view gives up the keys only once it's gone, after this pass; until then r, n and the rest
        // would go nowhere.
        DispatchQueue.main.async { [weak self] in
            guard let self, composerDraft == nil else { return }
            table.window?.makeFirstResponder(table)
        }
    }

    @objc private func noteClicked() { compose(at: table.clickedRow) }

    /// A click on a fold shows the lines in it.
    @objc private func rowClicked() {
        if case .fold = rows[safe: table.clickedRow] { unfold(table.clickedRow) }
    }

    /// Shows the unchanged lines folded at `row`, keeping them shown as the rows are made again.
    func unfold(_ row: Int) {
        guard case .fold(let path, let lines) = rows[safe: row] else { return }
        lines.forEach { unfolded.insert(LineKey(path, $0)) }
        let shown: [DiffRow] = lines.map { look.split ? .pair(path: path, old: $0, new: $0) : .line(path: path, $0) }
        rows.replaceSubrange(row...row, with: shown)
        shiftSelection(from: row + 1, by: shown.count - 1)
        table.beginUpdates()
        table.removeRows(at: [row])
        table.insertRows(at: IndexSet(integersIn: row..<row + shown.count))
        table.endUpdates()
        table.selectRowIndexes([row], byExtendingSelection: false)
    }

    /// How many folds there are, for a driven run's checks.
    var folds: Int { rows.reduce(0) { if case .fold = $1 { $0 + 1 } else { $0 } } }

    // The row's menu is made as it opens, for what was clicked: a line, a note or a file's heading.
    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        let row = table.clickedRow
        guard rows.indices.contains(row) else { return }
        let add = { (title: String, action: Selector, on: Bool) in
            let item = menu.addItem(withTitle: title, action: action, keyEquivalent: "")
            item.target = self
            item.state = on ? .on : .off
            return item
        }
        switch rows[row] {
        case .fold:
            _ = add("Show Unchanged Lines", #selector(rowClicked), false)
        case .line(_, let line) where line.kind != .hunk:
            if selectedText != nil, let selection = textSelection,
               (selection.start.row...selection.end.row).contains(row) {
                _ = add("Copy", #selector(copyTextClicked), false)
                _ = add("Explain", #selector(explainTextClicked), false)
            }
            _ = add("Add Note", #selector(noteClicked), false).isEnabled = look.oldSideMarks || line.new != nil
            _ = add("Copy Lines", #selector(copyClicked), false)
        case .pair:
            if selectedText != nil, let selection = textSelection,
               (selection.start.row...selection.end.row).contains(row) {
                _ = add("Copy", #selector(copyTextClicked), false)
                _ = add("Explain", #selector(explainTextClicked), false)
            }
            _ = add("Add Note", #selector(noteClicked), false).isEnabled =
                look.oldSideMarks || rows[row].line(on: textSide)?.new != nil
            _ = add("Copy Lines", #selector(copyClicked), false)
        case .note(let note):
            _ = add("Reply…", #selector(replyClicked), false)
            if !note.posted { _ = add("Edit…", #selector(editClicked), false) }
            _ = add(note.resolved ? "Reopen" : "Resolve", #selector(resolveClicked), false)
            if note.answers != nil {
                _ = add("Post Reply", #selector(promoteClicked), false).isEnabled = !note.posted
            } else if note.kind != .house && !note.posted && note.replyTo == nil {
                _ = add(note.promoted ? "Leave Out of Review" : "Add to Review", #selector(promoteClicked), false)
            }
            if note.kind == .house && !note.posted && notes.canSuggest {
                _ = add("Propose as a House Note File", #selector(proposeClicked), false)
            }
            let inks = NSMenu()
            for ink in NoteInk.allCases {
                let item = inks.addItem(withTitle: ink.title, action: #selector(inkClicked(_:)), keyEquivalent: "")
                item.target = self
                item.representedObject = ink.title
                item.state = note.kind == ink ? .on : .off
            }
            menu.addItem(withTitle: "Ink", action: nil, keyEquivalent: "").submenu = inks
            menu.addItem(.separator())
            _ = add("Delete Note", #selector(deleteClicked), false)
        case .comment(let comment):
            _ = add("Answer…", #selector(answerClicked), false).isEnabled = comment.id != nil && notes.canSuggest
        case .file(let file, let viewed):
            _ = add("Viewed", #selector(viewedClicked), viewed)
            _ = add("Copy Path", #selector(copyPathClicked), false).representedObject = file.path
        default:
            break
        }
    }

    private var clickedNote: DiffNote? { note(at: table.clickedRow) }
    @objc private func resolveClicked() { if let note = clickedNote { act(.resolve, note) } }
    @objc private func promoteClicked() { if let note = clickedNote { act(.promote, note) } }
    @objc private func deleteClicked() { if let note = clickedNote { act(.delete, note) } }
    @objc private func proposeClicked() { if let note = clickedNote { act(.propose, note) } }
    @objc private func replyClicked() { if let note = clickedNote { compose(.reply(note)) } }
    @objc private func editClicked() { if let note = clickedNote { compose(.edit(note)) } }
    @objc private func answerClicked() {
        if case .comment(let comment)? = rows[safe: table.clickedRow] { compose(.answer(comment)) }
    }

    @objc private func inkClicked(_ item: NSMenuItem) {
        guard let note = clickedNote, let ink = NoteInk.allCases.first(where: { $0.title == item.representedObject as? String })
        else { return }
        act(.ink(ink), note)
    }

    @objc private func viewedClicked() {
        if let path = rows[safe: table.clickedRow]?.path { toggleViewed(path) }
    }

    @objc private func copyPathClicked(_ item: NSMenuItem) {
        guard let path = item.representedObject as? String else { return }
        DiffPasteboard.put(path)
    }

    @objc private func copyTextClicked() { copyText() }
    @objc private func explainTextClicked() { explainSelection() }

    func tableViewSelectionDidChange(_ notification: Notification) {
        let row = table.selectedRow
        let note = note(at: row)?.id
        let file = rows[safe: row]?.path
        let comment: ForgeComment? = if case .comment(let comment)? = rows[safe: row] { comment } else { nil }
        // Told after this pass, since it changes state SwiftUI is drawing from.
        DispatchQueue.main.async { [weak self] in
            self?.selected(note, file)
            self?.notes.selectComment(comment)
        }
    }

    @objc private func copyClicked() {
        if !table.selectedRowIndexes.contains(table.clickedRow), table.clickedRow >= 0 {
            table.selectRowIndexes([table.clickedRow], byExtendingSelection: false)
        }
        copySelection()
    }

    /// Copies the selected rows' lines whole, for a selection of rows rather than of text.
    func copySelection() {
        let text = table.selectedRowIndexes.compactMap { index -> String? in
            rows[index].line(on: textSide).flatMap { $0.kind == .hunk ? nil : $0.text }
        }
        guard !text.isEmpty else { return }
        DiffPasteboard.put(text.joined(separator: "\n"))
    }

    // MARK: Moving through the diff

    /// The row being read: the selected one, or the first on screen.
    private var currentRow: Int {
        table.selectedRow >= 0 ? table.selectedRow : table.rows(in: table.visibleRect).location
    }

    private func isChange(_ row: Int) -> Bool {
        rows[safe: row]?.isChange ?? false
    }

    /// Whether `row` begins a change: a run of removed and added lines, with notes under them part of it.
    private func startsChange(_ row: Int) -> Bool {
        guard isChange(row) else { return false }
        var before = row - 1
        while before >= 0, isMark(before) { before -= 1 }
        return !isChange(before)
    }

    /// A note, a comment or the pinned stop: what's under a line rather than a line.
    private func isMark(_ row: Int) -> Bool {
        switch rows[safe: row] {
        case .note?, .comment?, .stop?, .house?: true
        default: false
        }
    }

    private func isFileRow(_ row: Int) -> Bool {
        if case .file = rows[safe: row] { true } else { false }
    }

    /// Goes to the next or previous change or file, selecting its first line, so `n` notes on it.
    func go(_ move: DiffMove) {
        guard !rows.isEmpty else { return }
        let here = currentRow
        let target: Int? = switch move {
        case .nextChange: rows.indices.first { $0 > here && startsChange($0) }
        case .previousChange: rows.indices.last { $0 < here && startsChange($0) }
        case .nextFile: rows.indices.first { $0 > here && isFileRow($0) }
        case .previousFile: rows.indices.last { $0 < here && isFileRow($0) }
        }
        guard let target else { NSSound.beep(); return }
        selectText(nil)
        table.selectRowIndexes([target], byExtendingSelection: false)
        switch move {
        case .nextFile, .previousFile:
            let top = table.rect(ofRow: target).minY - scrollView.contentInsets.top
            scrollView.contentView.scroll(to: NSPoint(x: 0, y: max(0, top)))
            scrollView.reflectScrolledClipView(scrollView.contentView)
        case .nextChange, .previousChange:
            // A change already in view stays put; one out of it is brought a third of the way down.
            let rect = table.rect(ofRow: target)
            let visible = scrollView.contentView.bounds
            if !visible.contains(rect) {
                let top = max(0, rect.minY - visible.height / 3)
                scrollView.contentView.scroll(to: NSPoint(x: visible.minX, y: top))
                scrollView.reflectScrolledClipView(scrollView.contentView)
            }
        }
        table.window?.makeFirstResponder(table)
    }

    /// What's selected, said for a driven run's checks: the row's file and line, or the selected text.
    var selectionSaid: String {
        let row = table.selectedRow
        let place: String = switch rows[safe: row] {
        case .line(let path, let line)?:
            "\(path):\(line.new.map { "\($0)" } ?? "-\(line.old ?? 0)")"
        case .pair(let path, _, _)? where rows[row].line(on: textSide) != nil:
            "\(path):\(Self.said(rows[row].line(on: textSide)!))"
        case .fold(let path, let lines)?: "\(path) fold of \(lines.count)"
        case .file(let file, _)?: "\(file.path)"
        case .note(let note)?: "note \(note.id)"
        case .comment(let comment)?: "comment \(comment.id.map { "\($0)" } ?? "?")"
        default: "none"
        }
        return place
    }

    private static func said(_ line: DiffLine) -> String {
        line.new.map { "\($0)" } ?? "-\(line.old ?? 0)"
    }

    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }

    /// A note's card is as wide as there's room for beside the gutter, up to a comfortable line length.
    private var noteWidth: CGFloat {
        look.split ? NoteCell.width(in: half - Metrics.splitGutter + Metrics.gutter)
            : NoteCell.width(in: scrollView.contentSize.width)
    }

    /// Where a card under a line starts: past the gutter, side by side under the side it's on.
    private func cardLeft(oldSide: Bool) -> CGFloat {
        look.split ? (oldSide ? 0 : half) + Metrics.splitGutter : Metrics.gutter
    }

    func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        switch rows[row] {
        case .file: return Metrics.file
        case .line, .pair: return Metrics.line
        case .fold: return Metrics.fold
        case .note(let note):
            return NoteCell.height(of: note, width: noteWidth, position: threadPosition(at: row))
        case .comment(let comment):
            let pos = threadPosition(at: row)
            return NoteCell.height(of: comment, width: noteWidth, position: pos, hasActions: pos == .bottom || pos == .standalone)
        case .stop(let stop): return NoteCell.height(of: stop, width: noteWidth)
        case .house(let file): return NoteCell.height(of: file, width: noteWidth)
        case .composer: return Metrics.composer + (composerDraft?.suggesting == true ? Metrics.suggestion : 0)
        }
    }

    func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool {
        switch rows[row] {
        case .line, .pair, .fold, .note, .comment, .file: true
        default: false
        }
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        switch rows[row] {
        case .file(let file, let viewed):
            let cell = reuse(FileCell.self, "file")
            cell.viewed = viewed
            cell.file = file
            return cell
        case .line(_, let line):
            let cell = reuse(LineCell.self, "line")
            cell.pair = nil
            cell.line = line
            cell.gutterMark = gutterMark(after: row)
            cell.selection = selected(in: row)
            return cell
        case .pair(_, let old, let new):
            let cell = reuse(LineCell.self, "line")
            cell.line = nil
            cell.half = half
            cell.selectionSide = textSide
            cell.pair = (old, new)
            cell.gutterMark = gutterMark(after: row)
            cell.selection = selected(in: row)
            return cell
        case .fold(_, let lines):
            let cell = reuse(FoldCell.self, "fold")
            cell.count = lines.count
            return cell
        case .note(let note):
            let pos = threadPosition(at: row)
            let actions = noteActions(for: note, position: pos)
            return card(NoteCell(note: note, actions: actions, position: pos), oldSide: note.oldSide)
        case .comment(let comment):
            let pos = threadPosition(at: row)
            let actions = pos == .bottom || pos == .standalone
                ? [NoteCell.CardAction(title: "Answer", symbol: "arrowshape.turn.up.left") { [weak self] in
                    self?.compose(.answer(comment))
                }]
                : []
            return card(NoteCell(comment: comment, actions: actions, position: pos), oldSide: comment.oldSide)
        case .stop(let stop):
            return card(NoteCell(stop: stop), oldSide: stop.oldSide)
        case .house(let file):
            return card(NoteCell(house: file), oldSide: false)
        case .composer(_, let line):
            if let composerView { return composerView }
            let draft = composerDraft ?? ComposerDraft(target: .line, code: line.text)
            composerDraft = draft
            let composer = NSHostingView(rootView: Composer(
                draft: draft,
                save: { [weak self] in self?.saveComposer() },
                cancel: { [weak self] in self?.closeComposer() },
                resized: { [weak self] in self?.composerResized() },
                canSuggest: notes.canSuggest && line.new != nil,
                leading: composerLeft(oldSide: line.new == nil)))
            let view = Visible(composer) { [weak self] in self?.scrollView.contentSize.width ?? 0 }
            composerView = view
            return view
        }
    }

    /// A selected row is marked by a bar down its left edge and a faint wash, so selected text over it still reads.
    func tableView(_ tableView: NSTableView, rowViewForRow row: Int) -> NSTableRowView? {
        let identifier = NSUserInterfaceItemIdentifier("row")
        if let view = tableView.makeView(withIdentifier: identifier, owner: nil) as? DiffRowView { return view }
        let view = DiffRowView()
        view.identifier = identifier
        return view
    }

    /// Where the box for a note starts: under its card's place, but side by side no further right than leaves the box
    /// its ink picker and buttons in the view.
    private func composerLeft(oldSide: Bool) -> CGFloat {
        guard look.split, !oldSide else { return cardLeft(oldSide: oldSide) }
        let room = scrollView.contentSize.width - Metrics.composerWidth
        return max(Metrics.splitGutter, min(cardLeft(oldSide: false), room))
    }

    /// Replies and Forge answers are indented as nested sub-cards, so each card keeps its own clean frame.
    private func threadPosition(at row: Int) -> NoteCell.ThreadPosition {
        .standalone
    }

    /// The accent colour for a line's left gutter tick when a note, comment or tour stop sits immediately beneath it.
    private func gutterMark(after row: Int) -> NSColor? {
        switch rows[safe: row + 1] {
        case .note(let note): note.kind == .house ? RedPenTheme.nsHouseInk : RedPenTheme.nsVermilion
        case .comment: RedPenTheme.nsForgeInk
        case .stop: RedPenTheme.nsTourInk
        case .house: RedPenTheme.nsHouseInk
        default: nil
        }
    }

    private func threadRoot(at row: Int) -> String? {
        guard rows.indices.contains(row) else { return nil }
        switch rows[row] {
        case .note(let note):
            if let answers = note.answers { return "c-\(answers)" }
            return "n-\(note.replyTo ?? note.id)"
        case .comment(let comment):
            return "c-\(comment.root ?? comment.id)"
        default:
            return nil
        }
    }

    private func noteActions(for note: DiffNote, position: NoteCell.ThreadPosition) -> [NoteCell.CardAction] {
        let isReply = note.replyTo != nil
        let isLastInThread = position == .standalone || position == .bottom
        var list: [NoteCell.CardAction] = []
        if !isReply || isLastInThread {
            list.append(NoteCell.CardAction(title: "Reply", symbol: "arrowshape.turn.up.left") { [weak self] in
                self?.compose(.reply(note))
            })
        }
        list.append(NoteCell.CardAction(
            title: note.resolved ? "Reopen" : "Resolve",
            symbol: note.resolved ? "arrow.uturn.backward" : "checkmark.circle",
            highlighted: note.resolved
        ) { [weak self] in
            self?.act(.resolve, note)
        })
        if note.answers != nil && !note.posted {
            list.append(NoteCell.CardAction(title: "Post Reply", symbol: "paperplane", highlighted: true) { [weak self] in
                self?.act(.promote, note)
            })
        } else if note.kind != .house && !note.posted && !isReply {
            let title = note.local
                ? (note.promoted ? "In Round" : "Add to Round")
                : (note.promoted ? "In Review" : "Add to Review")
            list.append(NoteCell.CardAction(title: title, symbol: note.promoted ? "checkmark.circle.fill" : "plus.circle",
                                            highlighted: note.promoted) { [weak self] in
                self?.act(.promote, note)
            })
        }
        if !note.posted {
            list.append(NoteCell.CardAction(title: "Edit", symbol: "pencil") { [weak self] in
                self?.compose(.edit(note))
            })
        }
        return list
    }

    /// A card under a line, as wide as there's room for, under its side when side by side.
    private func card(_ cell: NoteCell, oldSide: Bool) -> NSView {
        cell.left = cardLeft(oldSide: oldSide)
        cell.cardWidth = noteWidth
        // Side by side, the right half's cards are past the view's width when the lines are short.
        return Visible(cell) { [weak self] in
            guard let self else { return 0 }
            return look.split ? column.width : scrollView.contentSize.width
        }
    }

    private func reuse<Cell: NSView>(_ type: Cell.Type, _ name: String) -> Cell {
        let identifier = NSUserInterfaceItemIdentifier(name)
        if let cell = table.makeView(withIdentifier: identifier, owner: nil) as? Cell { return cell }
        let cell = Cell()
        cell.identifier = identifier
        return cell
    }
}

/// A row as wide as the diff you can see rather than its longest line, so a note's words and the composer's buttons
/// aren't off to the right.
final class Visible: NSView {
    private let content: NSView
    private let width: () -> CGFloat

    init(_ content: NSView, width: @escaping () -> CGFloat) {
        self.content = content
        self.width = width
        super.init(frame: .zero)
        addSubview(content)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not made from a nib") }

    override func layout() {
        super.layout()
        let visible = width()
        content.frame = NSRect(x: 0, y: 0, width: visible > 0 ? min(bounds.width, visible) : bounds.width,
                               height: bounds.height)
    }
}

extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}

final class DiffTable: NSTableView {
    var noteOnSelection: () -> Void = {}
    var reply: () -> Void = {}
    var edit: () -> Void = {}
    var deleteSelection: () -> Void = {}
    var copyLines: () -> Void = {}
    var selectAllLines: () -> Void = {}
    var move: (DiffMove) -> Void = { _ in }
    /// ⇧S, as in the GPUI app: only what's new since the last look, or everything.
    var since: () -> Void = {}
    /// Takes the text selection away, saying whether there was one.
    var clearText: () -> Bool = { false }
    var mouseDownText: (_ point: NSPoint, _ clicks: Int, _ extending: Bool) -> Bool = { _, _, _ in false }
    var mouseDraggedText: (NSEvent) -> Void = { _ in }
    var mouseUpText: () -> Void = {}
    private var selectingText = false

    override func keyDown(with event: NSEvent) {
        let plain = event.modifierFlags.intersection([.command, .option, .control]).isEmpty
        let key = event.charactersIgnoringModifiers ?? ""
        if plain && (key == "n" || event.keyCode == 36) {
            noteOnSelection()
        } else if plain && (event.keyCode == 51 || event.keyCode == 117) {
            // Delete and Forward Delete take the selected note away, as in a list; Undo brings it back.
            deleteSelection()
        } else if plain, let wanted = Self.moves[event.characters ?? ""] {
            move(wanted)
        } else if plain && event.characters == "S" {
            since()
        } else if plain && event.characters == "r" {
            reply()
        } else if plain && event.characters == "E" {
            edit()
        } else if plain && event.keyCode == 53 && clearText() {
            // Escape takes a text selection away first, before anything around the diff has it.
        } else {
            super.keyDown(with: event)
        }
    }

    /// The reader's keys for moving, as in a pager: j and k from change to change, J and K from file to file.
    private static let moves: [String: DiffMove] = [
        "j": .nextChange, "k": .previousChange, "J": .nextFile, "K": .previousFile,
    ]

    override func mouseDown(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        selectingText = mouseDownText(point, event.clickCount, event.modifierFlags.contains(.shift))
        // A double click in the code selects a word, as text does; elsewhere it's the table's, which opens a note.
        if !selectingText { super.mouseDown(with: event) }
    }

    override func mouseDragged(with event: NSEvent) {
        if selectingText { mouseDraggedText(event) } else { super.mouseDragged(with: event) }
    }

    override func mouseUp(with event: NSEvent) {
        if selectingText {
            selectingText = false
            mouseUpText()
        } else {
            super.mouseUp(with: event)
        }
    }

    /// Over the code, the pointer is a text cursor, as it is over any text that can be selected.
    override func resetCursorRects() {
        super.resetCursorRects()
        if let half = (delegate as? DiffController).flatMap({ $0.look.split ? $0.half : nil }) {
            for left in [0, half] {
                addCursorRect(NSRect(x: left + Metrics.splitGutter, y: visibleRect.minY,
                                     width: max(0, half - Metrics.splitGutter), height: visibleRect.height),
                              cursor: .iBeam)
            }
        } else {
            addCursorRect(NSRect(x: Metrics.gutter, y: visibleRect.minY, width: max(0, bounds.width - Metrics.gutter),
                                 height: visibleRect.height), cursor: .iBeam)
        }
    }

    @objc func copy(_ sender: Any?) { copyLines() }
    override func selectAll(_ sender: Any?) { selectAllLines() }
}

/// A selected row: a bar in the accent colour down its left edge and a faint wash of it, rather than the list's solid
/// highlight, which would hide selected text and the diff's own colours.
final class DiffRowView: NSTableRowView {
    override func drawSelection(in dirtyRect: NSRect) {
        let accent = RedPenTheme.nsVermilion
        accent.withAlphaComponent(isEmphasized ? 0.11 : 0.05).setFill()
        bounds.fill(using: .sourceOver)
        (isEmphasized ? accent : NSColor.tertiaryLabelColor).setFill()
        NSRect(x: 0, y: 0, width: 3, height: bounds.height).fill()
    }

    // The cells draw their own text in their own colours, selected or not.
    override var interiorBackgroundStyle: NSView.BackgroundStyle { .normal }
}

final class LineCell: NSView {
    var line: DiffLine? { didSet { needsDisplay = true; setAccessibilityLabel(line?.text) } }
    var gutterMark: NSColor? { didSet { if oldValue != gutterMark { needsDisplay = true } } }
    /// Side by side: the old line on the left and the new on the right, either missing where nothing's beside it.
    var pair: (old: DiffLine?, new: DiffLine?)? {
        didSet {
            needsDisplay = true
            setAccessibilityLabel(pair.map { [$0.old?.text, $0.new?.text].compactMap(\.self).joined(separator: " → ") })
        }
    }
    var half: CGFloat = 0 { didSet { if oldValue != half { needsDisplay = true } } }
    /// Side by side, the side the selection is on.
    var selectionSide = DiffSide.new
    /// The part of the line selected as text, and whether the selection runs on to the next line.
    var selection: (Range<Int>, throughEnd: Bool)? {
        didSet {
            if oldValue?.0 != selection?.0 || oldValue?.throughEnd != selection?.throughEnd { needsDisplay = true }
        }
    }
    override var isFlipped: Bool { true }

    /// Where the code starts: past the line numbers and the mark.
    static var textX: CGFloat { Metrics.gutter + 4 }
    /// Side by side, where each half's code starts within it.
    static var splitTextX: CGFloat { Metrics.splitGutter + 4 }
    private static let tabColumns = 4

    /// Tabs are kept in the text, so copying gives the code as written, and drawn every four columns, made again
    /// when the text size changes.
    private static var paragraph: NSParagraphStyle {
        if let made = madeParagraph, made.scale == Metrics.scale { return made.style }
        let style = NSMutableParagraphStyle()
        style.tabStops = []
        style.defaultTabInterval = CGFloat(tabColumns) * Metrics.character
        style.lineBreakMode = .byClipping
        madeParagraph = (Metrics.scale, style)
        return style
    }
    private static var madeParagraph: (scale: CGFloat, style: NSParagraphStyle)?

    /// How many columns `text` takes, with each tab to the next stop.
    static func columns(of text: String) -> Int {
        var columns = 0
        for unit in text.utf16 {
            columns = unit == 9 ? (columns / tabColumns + 1) * tabColumns : columns + 1
        }
        return columns
    }

    /// The line's text in its syntax colours.
    static func attributed(_ line: DiffLine) -> NSAttributedString {
        let color: NSColor = line.kind == .hunk ? .secondaryLabelColor : .labelColor
        let text = NSMutableAttributedString(
            string: line.text, attributes: [.font: Metrics.font, .foregroundColor: color, .paragraphStyle: paragraph])
        for span in line.spans {
            let range = NSRange(location: Int(span.start), length: Int(span.length))
            guard NSMaxRange(range) <= text.length else { continue }
            text.addAttribute(.foregroundColor, value: span.kind.color, range: range)
            if span.kind == .heading { text.addAttribute(.font, value: Metrics.bold, range: range) }
        }
        return text
    }

    /// The offset in `line`'s text nearest `x`, in the table's points.
    /// The caret nearest the point, as text puts it: in the left half of a character, before it.
    static func offset(in line: DiffLine, at x: CGFloat, textX: CGFloat = textX) -> Int {
        let typeset = CTLineCreateWithAttributedString(attributed(line))
        let wanted = x - textX
        var best = (offset: 0, distance: CGFloat.greatestFiniteMagnitude)
        // Each character's leading and trailing edges, the trailing one being the caret after it.
        CTLineEnumerateCaretOffsets(typeset) { caret, index, leading, _ in
            let distance = abs(caret - wanted)
            if distance < best.distance { best = (leading ? index : index + 1, distance) }
        }
        return min(max(best.offset, 0), line.text.utf16.count)
    }

    /// The word around `offset`, as a double click selects it.
    static func word(in line: DiffLine, at offset: Int) -> Range<Int> {
        let text = NSAttributedString(string: line.text)
        guard text.length > 0 else { return 0..<0 }
        let range = text.doubleClick(at: min(offset, text.length - 1))
        return range.location..<NSMaxRange(range)
    }

    override func draw(_ dirtyRect: NSRect) {
        let focused = window?.firstResponder === superview?.superview
        if let pair {
            let left = NSRect(x: 0, y: 0, width: half, height: bounds.height)
            let right = NSRect(x: half, y: 0, width: max(0, bounds.width - half), height: bounds.height)
            Self.draw(pair.old, in: left, numbers: [(pair.old?.old, Metrics.splitGutter - 14 * Metrics.scale)],
                      textX: Self.splitTextX, side: .old,
                      selection: selectionSide == .old ? selection : nil, focused: focused)
            Self.draw(pair.new, in: right, numbers: [(pair.new?.new, Metrics.splitGutter - 14 * Metrics.scale)],
                      textX: Self.splitTextX, side: .new,
                      selection: selectionSide == .new ? selection : nil, focused: focused)
            NSColor.separatorColor.setFill()
            NSRect(x: half - 0.5, y: 0, width: 1, height: bounds.height).fill()
            return
        }
        guard let line else { return }
        Self.draw(line, in: bounds, numbers: [(line.old, 40 * Metrics.scale), (line.new, 82 * Metrics.scale)],
                  textX: Self.textX, side: nil,
                  selection: selection, focused: focused, gutterMark: gutterMark)
    }

    /// Draws `line` in `rect`: its colour by kind, its numbers right-aligned at the points given, its mark, its text
    /// from `textX`, and what's selected of it. Side by side, a half with no line is shaded, as nothing's there.
    private static func draw(
        _ line: DiffLine?, in rect: NSRect, numbers: [(UInt32?, CGFloat)], textX: CGFloat, side: DiffSide?,
        selection: (Range<Int>, throughEnd: Bool)?, focused: Bool, gutterMark: NSColor? = nil
    ) {
        guard let line else {
            NSColor.quaternaryLabelColor.withAlphaComponent(0.06).setFill()
            rect.fill(using: .sourceOver)
            return
        }
        // Desaturated sage and dusty-rose tints so deletions never clash with Red Pen vermilion marks.
        let background: NSColor? = switch line.kind {
        case .added: RedPenTheme.nsDiffAddBg
        case .removed: RedPenTheme.nsDiffDelBg
        case .hunk: RedPenTheme.nsDiffHunkBg
        case .context: nil
        }
        if let background {
            background.setFill()
            rect.fill(using: .sourceOver)
        }
        if let gutterMark {
            gutterMark.setFill()
            NSRect(x: rect.minX, y: rect.minY, width: 3.5, height: rect.height).fill()
        }
        let numColor: NSColor = switch line.kind {
        case .added: RedPenTheme.nsDiffAddText.withAlphaComponent(0.8)
        case .removed: RedPenTheme.nsDiffDelText.withAlphaComponent(0.8)
        default: .tertiaryLabelColor
        }
        let attributes: [NSAttributedString.Key: Any] = [
            .font: Metrics.font, .foregroundColor: numColor,
        ]
        for (number, right) in numbers {
            guard let number else { continue }
            let text = "\(number)" as NSString
            text.draw(at: NSPoint(x: rect.minX + right - text.size(withAttributes: attributes).width, y: 1),
                      withAttributes: attributes)
        }
        let text = attributed(line)
        if let (range, throughEnd) = selection {
            let typeset = CTLineCreateWithAttributedString(text)
            let from = CTLineGetOffsetForStringIndex(typeset, range.lowerBound, nil)
            let to = throughEnd ? rect.width - textX
                : CTLineGetOffsetForStringIndex(typeset, range.upperBound, nil)
            (focused ? RedPenTheme.nsHighlightBg : NSColor.unemphasizedSelectedTextBackgroundColor).setFill()
            NSRect(x: rect.minX + textX + from, y: 0, width: max(to - from, 0), height: rect.height).fill()
        }
        let mark = switch line.kind {
        case .added: "+"
        case .removed: "−"
        default: ""
        }
        (mark as NSString).draw(at: NSPoint(x: rect.minX + textX - 12 * Metrics.scale, y: 1), withAttributes: attributes)
        NSGraphicsContext.saveGraphicsState()
        // Side by side, a long line is cut at its half rather than running into the other.
        if side != nil { NSBezierPath(rect: rect).addClip() }
        text.draw(at: NSPoint(x: rect.minX + textX, y: 1))
        NSGraphicsContext.restoreGraphicsState()
    }
}

extension SpanKind {
    var color: NSColor {
        switch self {
        case .keyword: .systemPink
        case .string: .systemRed
        case .comment: .secondaryLabelColor
        case .type: .systemTeal
        case .function: .systemBlue
        case .constant: .systemPurple
        case .attribute: .systemOrange
        case .property: .systemIndigo
        case .heading: .labelColor
        }
    }
}

final class FileCell: NSView {
    var viewed = false
    var file: DiffFile? {
        didSet {
            needsDisplay = true
            setAccessibilityLabel(file.map { viewed ? "\($0.path), viewed" : $0.path })
        }
    }
    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        guard let file else { return }
        RedPenTheme.nsChromeBg.setFill()
        bounds.fill()
        RedPenTheme.nsHairline.setFill()
        NSRect(x: 0, y: 0, width: bounds.width, height: 1).fill()
        NSRect(x: 0, y: bounds.height - 1, width: bounds.width, height: 1).fill()
        let path = NSAttributedString(string: file.path, attributes: [
            .font: NSFont.systemFont(ofSize: (13 * Metrics.scale).rounded(), weight: .semibold),
            .foregroundColor: NSColor.labelColor,
        ])
        // Centred in the row, whose height follows the text size.
        let top = ((bounds.height - path.size().height) / 2).rounded()
        path.draw(at: NSPoint(x: 14, y: top))
        let counts = NSMutableAttributedString()
        if file.added > 0 {
            counts.append(NSAttributedString(string: "+\(file.added)", attributes: [
                .font: Metrics.font, .foregroundColor: RedPenTheme.nsDiffAddText,
            ]))
        }
        if file.removed > 0 {
            if counts.length > 0 { counts.append(NSAttributedString(string: "  ", attributes: [.font: Metrics.font])) }
            counts.append(NSAttributedString(string: "−\(file.removed)", attributes: [
                .font: Metrics.font, .foregroundColor: RedPenTheme.nsDiffDelText,
            ]))
        }
        if counts.length > 0 {
            counts.draw(at: NSPoint(x: 26 + path.size().width, y: top + 1))
        }
        if viewed {
            let mark = NSAttributedString(string: "✓ Viewed", attributes: [
                .font: NSFont.systemFont(ofSize: (11 * Metrics.scale).rounded(), weight: .medium),
                .foregroundColor: NSColor.secondaryLabelColor,
            ])
            mark.draw(at: NSPoint(x: 40 + path.size().width + counts.size().width, y: top + 1))
        }
    }
}

/// A note or a review comment under its line, as tall as its words, drawn in its ink: a bar down its left edge and
/// its heading in the ink's colour, faded once resolved. A reply, or an Answer to a comment, is set in under what it
/// answers, and a suggested change shows as the lines going and the lines coming.
final class NoteCell: NSView {
    private static let padding: CGFloat = 10
    private static let actionBarHeight: CGFloat = 26
    /// How far a reply is set in under what it answers.
    static let replyIndent: CGFloat = 28

    enum ThreadPosition {
        case standalone, top, middle, bottom

        var topMargin: CGFloat { (self == .middle || self == .bottom) ? 0 : 5 }
        var bottomMargin: CGFloat { (self == .top || self == .middle) ? 0 : 5 }
        var roundTop: Bool { self == .standalone || self == .top }
        var roundBottom: Bool { self == .standalone || self == .bottom }
        var joinsAbove: Bool { self == .middle || self == .bottom }
    }

    struct CardAction {
        let title: String
        let symbol: String
        var highlighted = false
        let run: () -> Void
    }

    /// The heading, the words, and the colour; tags such as In Review follow the heading.
    struct Look {
        var heading: String
        var tags: [String]
        var body: String
        var color: NSColor
        var faded: Bool
        var indent: CGFloat = 0
        /// The code a suggestion would replace, and what with.
        var change: (old: String, new: String)?
        /// A tour's stop is upright whatever notes are, as the GPUI app's card is.
        var upright = false
    }

    private static func words(of look: Look) -> NSAttributedString {
        let words = NSMutableAttributedString(string: look.heading, attributes: [
            .font: NSFont.systemFont(ofSize: 11, weight: .bold), .foregroundColor: look.color,
        ])
        for tag in look.tags {
            words.append(NSAttributedString(string: "  ·  \(tag)", attributes: [
                .font: NSFont.systemFont(ofSize: 11, weight: .medium), .foregroundColor: NSColor.secondaryLabelColor,
            ]))
        }
        if !look.body.isEmpty {
            words.append(NSAttributedString(string: "\n" + look.body, attributes: [
                .font: NoteWords.font(upright: look.upright),
                .foregroundColor: look.upright ? NSColor.labelColor : NoteWords.color(ink: look.color),
            ]))
        }
        if let change = look.change {
            words.append(Self.change(change))
        }
        return words
    }

    /// A suggested change as a small diff: the lines it replaces, then the lines it puts there.
    private static func change(_ change: (old: String, new: String)) -> NSAttributedString {
        let text = NSMutableAttributedString(string: "\n")
        let paragraph = NSMutableParagraphStyle()
        paragraph.paragraphSpacingBefore = 4
        func lines(_ code: String, mark: String, color: NSColor) {
            for line in code.split(separator: "\n", omittingEmptySubsequences: false) {
                text.append(NSAttributedString(string: "\(mark) \(line)\n", attributes: [
                    .font: Metrics.font, .foregroundColor: NSColor.labelColor,
                    .backgroundColor: color.withAlphaComponent(0.14), .paragraphStyle: paragraph,
                ]))
            }
        }
        lines(change.old, mark: "−", color: RedPenTheme.nsDiffDelText)
        if !change.new.isEmpty { lines(change.new, mark: "+", color: RedPenTheme.nsDiffAddText) }
        // The last line's break would add a blank line under the code.
        text.deleteCharacters(in: NSRange(location: text.length - 1, length: 1))
        return text
    }

    static func width(in visible: CGFloat) -> CGFloat {
        visible > 0 ? max(240, min(Metrics.noteWidth, visible - Metrics.gutter - 16)) : Metrics.noteWidth
    }

    private static func height(
        of look: Look, width: CGFloat, hasActions: Bool = false, position: ThreadPosition = .standalone
    ) -> CGFloat {
        let bounds = words(of: look).boundingRect(
            with: NSSize(width: width - look.indent - 2 * padding - 6, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading])
        return ceil(bounds.height) + 2 * padding + position.topMargin + position.bottomMargin
            + (hasActions ? actionBarHeight : 0)
    }

    static func look(of note: DiffNote) -> Look {
        let isReply = note.replyTo != nil
        var tags: [String] = isReply ? ["reply"] : [note.by]
        if note.answers != nil {
            tags.append(note.posted ? "Posted" : "Draft, not on the Forge")
        } else if note.posted {
            // Local Changes' notes go to their agent in a Round, not to a Forge.
            tags.append(note.local ? "Sent" : note.kind == .house ? "Proposed" : "Posted")
        } else if note.promoted {
            tags.append(note.local ? "In Round" : "In Review")
        }
        if note.suggestion != nil { tags.append("Suggests a change") }
        if note.edited { tags.append("Edited") }
        if note.resolved { tags.append("Resolved") }
        let heading: String
        let color: NSColor
        if note.answers != nil {
            heading = "ANSWER"
            color = RedPenTheme.nsVermilion
        } else if isReply {
            heading = note.by == "you" ? "YOU" : note.by.uppercased()
            color = note.by == "you" ? RedPenTheme.nsVermilion : RedPenTheme.nsAgentInk
        } else {
            heading = note.kind.title.uppercased()
            color = note.promoted && note.kind == .note ? RedPenTheme.nsVermilion : note.kind.color
        }
        return Look(heading: heading, tags: tags, body: note.body,
                    color: color, faded: note.resolved,
                    indent: (isReply || note.answers != nil) ? Self.replyIndent : 0,
                    change: note.suggestion.map { (note.code, $0) })
    }

    static func look(of comment: ForgeComment) -> Look {
        let answering = comment.root != nil && comment.root != comment.id
        return Look(heading: comment.author, tags: [answering ? "reply on the Forge" : "on the Forge"],
                    body: comment.body, color: RedPenTheme.nsForgeInk,
                    faded: comment.bot, indent: answering ? Self.replyIndent : 0)
    }

    static func look(of file: HouseFile) -> Look {
        Look(heading: "HOUSE", tags: (file.by.isEmpty ? [] : [file.by]) + [file.file], body: file.body,
             color: NoteInk.house.color, faded: false)
    }

    static func height(of note: DiffNote, width: CGFloat, position: ThreadPosition = .standalone) -> CGFloat {
        height(of: look(of: note), width: width, hasActions: true, position: position)
    }
    static func height(
        of comment: ForgeComment, width: CGFloat, position: ThreadPosition = .standalone, hasActions: Bool = true
    ) -> CGFloat {
        height(of: look(of: comment), width: width, hasActions: hasActions, position: position)
    }
    static func height(of file: HouseFile, width: CGFloat) -> CGFloat { height(of: look(of: file), width: width) }

    static func look(of stop: PinnedStop) -> Look {
        Look(heading: "TOUR · STOP \(stop.number)", tags: [stop.title], body: stop.body, color: RedPenTheme.nsTourInk,
             faded: false, upright: true)
    }

    static func height(of stop: PinnedStop, width: CGFloat) -> CGFloat { height(of: look(of: stop), width: width) }

    private let look: Look
    private let actions: [CardAction]
    private let position: ThreadPosition
    private var actionBar: NSStackView?
    /// Where the card starts, and its width; with none, past the gutter, as wide as there's room for.
    var left = Metrics.gutter
    var cardWidth: CGFloat?
    override var isFlipped: Bool { true }

    convenience init(note: DiffNote, actions: [CardAction] = [], position: ThreadPosition = .standalone) {
        self.init(look: Self.look(of: note), actions: actions, position: position)
        let what = note.answers != nil ? "Answer" : note.replyTo != nil ? "Reply" : note.kind.title
        setAccessibilityLabel("\(what) by \(note.by)\(note.resolved ? ", resolved" : ""): \(note.body)")
    }

    convenience init(stop: PinnedStop) {
        self.init(look: Self.look(of: stop))
        setAccessibilityLabel("Tour stop \(stop.number), \(stop.title): \(stop.body)")
    }

    convenience init(comment: ForgeComment, actions: [CardAction] = [], position: ThreadPosition = .standalone) {
        self.init(look: Self.look(of: comment), actions: actions, position: position)
        setAccessibilityLabel("Review comment by \(comment.author): \(comment.body)")
    }

    convenience init(house file: HouseFile) {
        self.init(look: Self.look(of: file))
        setAccessibilityLabel("House note from \(file.file): \(file.body)")
    }

    private init(look: Look, actions: [CardAction] = [], position: ThreadPosition = .standalone) {
        self.look = look
        self.actions = actions
        self.position = position
        super.init(frame: .zero)
        alphaValue = look.faded ? 0.55 : 1
        if !actions.isEmpty {
            let stack = NSStackView()
            stack.orientation = .horizontal
            stack.alignment = .centerY
            stack.spacing = 6
            for (index, action) in actions.enumerated() {
                let button = CardPillButton(title: action.title, symbol: action.symbol, highlighted: action.highlighted)
                button.tag = index
                button.target = self
                button.action = #selector(pillClicked(_:))
                stack.addArrangedSubview(button)
            }
            addSubview(stack)
            actionBar = stack
        }
    }

    @objc private func pillClicked(_ sender: NSButton) {
        guard actions.indices.contains(sender.tag) else { return }
        actions[sender.tag].run()
    }

    private var cardRect: NSRect {
        let width = (cardWidth ?? Self.width(in: bounds.width)) - look.indent
        let top = position.topMargin
        let bottom = position.bottomMargin
        return NSRect(x: left + look.indent, y: top, width: width, height: max(0, bounds.height - top - bottom))
    }

    override func layout() {
        super.layout()
        guard let bar = actionBar else { return }
        let card = cardRect
        bar.frame = NSRect(
            x: card.minX + Self.padding + 3,
            y: card.maxY - Self.actionBarHeight - 2,
            width: max(0, card.width - 2 * Self.padding - 3),
            height: Self.actionBarHeight - 4
        )
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not made from a nib") }

    /// Rounded-rect path that rounds only the outer corners of a stitched thread card.
    private static func cardPath(in rect: NSRect, roundTop: Bool, roundBottom: Bool, radius: CGFloat = 8) -> NSBezierPath {
        if roundTop && roundBottom { return NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius) }
        let path = NSBezierPath()
        let tr = roundTop ? radius : 0
        let br = roundBottom ? radius : 0
        path.move(to: NSPoint(x: rect.minX + tr, y: rect.minY))
        path.line(to: NSPoint(x: rect.maxX - tr, y: rect.minY))
        if tr > 0 {
            path.appendArc(withCenter: NSPoint(x: rect.maxX - tr, y: rect.minY + tr), radius: tr, startAngle: 270, endAngle: 0, clockwise: false)
        }
        path.line(to: NSPoint(x: rect.maxX, y: rect.maxY - br))
        if br > 0 {
            path.appendArc(withCenter: NSPoint(x: rect.maxX - br, y: rect.maxY - br), radius: br, startAngle: 0, endAngle: 90, clockwise: false)
        }
        path.line(to: NSPoint(x: rect.minX + br, y: rect.maxY))
        if br > 0 {
            path.appendArc(withCenter: NSPoint(x: rect.minX + br, y: rect.maxY - br), radius: br, startAngle: 90, endAngle: 180, clockwise: false)
        }
        path.line(to: NSPoint(x: rect.minX, y: rect.minY + tr))
        if tr > 0 {
            path.appendArc(withCenter: NSPoint(x: rect.minX + tr, y: rect.minY + tr), radius: tr, startAngle: 180, endAngle: 270, clockwise: false)
        }
        path.close()
        return path
    }

    override func draw(_ dirtyRect: NSRect) {
        let card = cardRect
        let shape = Self.cardPath(in: card, roundTop: position.roundTop, roundBottom: position.roundBottom)
        // Editorial proofmark card: warm tinted surface, crisp 3pt left ink bar, and a quiet hairline border.
        RedPenTheme.nsCanvasBg.setFill()
        shape.fill()
        look.color.withAlphaComponent(0.06).setFill()
        shape.fill()
        NSGraphicsContext.saveGraphicsState()
        shape.addClip()
        look.color.setFill()
        NSRect(x: card.minX, y: card.minY, width: 3.5, height: card.height).fill()
        NSGraphicsContext.restoreGraphicsState()
        RedPenTheme.nsHairline.setStroke()
        shape.lineWidth = 0.75
        shape.stroke()
        if position.joinsAbove {
            RedPenTheme.nsHairline.setFill()
            NSRect(x: card.minX + 3.5, y: card.minY, width: max(0, card.width - 3.5), height: 1).fill()
        }
        // Match `height(of:width:)`'s exact text width so the last word never clips at the right edge.
        var textRect = NSRect(
            x: card.minX + Self.padding + 3,
            y: card.minY + Self.padding,
            width: max(0, card.width - 2 * Self.padding - 6),
            height: max(0, card.height - 2 * Self.padding - (actions.isEmpty ? 0 : Self.actionBarHeight))
        )
        if textRect.height < 0 { textRect.size.height = 0 }
        Self.words(of: look).draw(
            with: textRect,
            options: [.usesLineFragmentOrigin, .usesFontLeading])
    }
}

/// The box under a line for a note, a reply, a note's words again or an Answer. A new note on a line the pull request
/// keeps or adds can suggest a change: the line's code, to edit into what it should be.
struct Composer: View {
    @Bindable var draft: ComposerDraft
    let save: () -> Void
    let cancel: () -> Void
    /// The box grew or shrank.
    var resized: () -> Void = {}
    var canSuggest = false
    /// Where it starts: past the gutter, or side by side under the side the line is on.
    var leading = Metrics.gutter
    @FocusState private var focused: Bool

    /// A reply and an Answer are in pencil, as the GPUI app writes them.
    private var choosesInk: Bool {
        switch draft.target {
        case .line, .edit: true
        case .reply, .answer: false
        }
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 6) {
            HStack {
                if let heading = draft.target.heading {
                    Text(heading).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                }
                if choosesInk {
                    Picker("Ink", selection: $draft.ink) {
                        ForEach(NoteInk.allCases, id: \.self) { ink in
                            Label(ink.title, systemImage: ink.symbol).tag(ink)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                    .help("Choose the ink with ⌃⌥1 to ⌃⌥4")
                }
                Spacer()
                if canSuggest && draft.target == .line {
                    Toggle("Suggest a Change", isOn: $draft.suggesting)
                        .toggleStyle(.checkbox)
                        .disabled(draft.ink == .house)
                        .help("Put code in place of this line, which the author can commit from the Forge")
                }
            }
            // The inks' keys, reachable while typing.
            .background {
                if choosesInk {
                    ForEach(NoteInk.allCases, id: \.self) { ink in
                        Button(ink.title) { draft.ink = ink }
                            .keyboardShortcut(KeyEquivalent(ink.digit), modifiers: [.control, .option])
                            .opacity(0)
                    }
                }
            }
            TextEditor(text: $draft.text)
                .font(.body)
                .focused($focused)
                .scrollContentBackground(.hidden)
                .padding(4)
                .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).stroke(.separator))
            if draft.suggesting {
                TextEditor(text: $draft.suggestion)
                    .font(.system(size: 12, design: .monospaced))
                    .scrollContentBackground(.hidden)
                    .padding(4)
                    .background(Color.green.opacity(0.08), in: .rect(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(.separator))
                    .frame(height: Metrics.suggestion - 6)
                    .accessibilityLabel("The code to put in place of the line")
            }
            HStack {
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Button(draft.target.title, action: save)
                    .keyboardShortcut(.return, modifiers: .command)
                    .buttonStyle(.borderedProminent)
                    .disabled(!draft.canSave)
            }
        }
        .padding(.vertical, 6)
        .frame(maxWidth: Metrics.noteWidth)
        .padding(.leading, leading)
        .padding(.trailing, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear { focused = true }
        .onChange(of: draft.suggesting) { _, suggesting in
            if suggesting && draft.ink == .house { draft.ink = .consider }
            resized()
        }
    }
}

/// Compact pill button drawn inside `NoteCell`'s action bar (Reply, Resolve, Add to Review, Edit, Answer).
private final class CardPillButton: NSButton {
    private let highlightedStyle: Bool
    private var hovered = false

    init(title: String, symbol: String, highlighted: Bool) {
        self.highlightedStyle = highlighted
        super.init(frame: .zero)
        self.title = title
        let config = NSImage.SymbolConfiguration(pointSize: 10, weight: .medium)
        self.image = NSImage(systemSymbolName: symbol, accessibilityDescription: title)?.withSymbolConfiguration(config)
        self.imagePosition = .imageLeading
        self.isBordered = false
        self.font = .systemFont(ofSize: 11, weight: .medium)
        self.contentTintColor = highlighted ? .controlAccentColor : .secondaryLabelColor
        self.wantsLayer = true
        self.layer?.cornerRadius = 10
        self.layer?.borderWidth = 0.5
        updateLook()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not made from a nib") }

    override var intrinsicContentSize: NSSize {
        let base = super.intrinsicContentSize
        return NSSize(width: base.width + 14, height: 20)
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow], owner: self))
    }

    override func mouseEntered(with event: NSEvent) {
        hovered = true
        updateLook()
    }

    override func mouseExited(with event: NSEvent) {
        hovered = false
        updateLook()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateLook()
    }

    private func updateLook() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            let fill: NSColor = if highlightedStyle {
                NSColor.controlAccentColor.withAlphaComponent(hovered ? 0.22 : 0.14)
            } else {
                NSColor.labelColor.withAlphaComponent(hovered ? 0.10 : 0.055)
            }
            let border: NSColor = highlightedStyle
                ? NSColor.controlAccentColor.withAlphaComponent(0.32)
                : NSColor.separatorColor
            layer?.backgroundColor = fill.cgColor
            layer?.borderColor = border.cgColor
        }
    }
}
