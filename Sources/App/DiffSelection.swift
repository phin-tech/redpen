import AppKit

/// A place in the diff's text: a row of the table and a UTF-16 offset into its line, as `NSString` counts.
struct TextPoint: Comparable {
    var row: Int
    var offset: Int

    static func < (a: TextPoint, b: TextPoint) -> Bool {
        (a.row, a.offset) < (b.row, b.offset)
    }
}

/// Text selected across lines of one file, from where the drag began to where it is.
struct TextSelection {
    var anchor: TextPoint
    var head: TextPoint

    var start: TextPoint { min(anchor, head) }
    var end: TextPoint { max(anchor, head) }
    var isEmpty: Bool { anchor == head }

    /// The part of the line at `row` selected, and whether the selection runs on past its end.
    func range(in row: Int, length: Int) -> (Range<Int>, throughEnd: Bool)? {
        let (start, end) = (start, end)
        guard !isEmpty, start.row <= row, row <= end.row else { return nil }
        let from = row == start.row ? min(start.offset, length) : 0
        let to = row == end.row ? min(end.offset, length) : length
        return (from..<max(from, to), row < end.row)
    }
}

/// Where the pasteboard is: the Mac's own, or in a driven run one of its own, so a drive never touches what Sam
/// copied.
@MainActor enum DiffPasteboard {
    static let shared: NSPasteboard = {
        guard Driver.isDriving else { return .general }
        // A named pasteboard outlives the run, so each drive starts with it empty.
        let board = NSPasteboard(name: .init("tech.phin.redpen.native.drive"))
        board.clearContents()
        return board
    }()

    static func put(_ text: String) {
        shared.clearContents()
        shared.setString(text, forType: .string)
    }
}

/// Selecting text by dragging over the code column, and copying just that: no line numbers or marks. A drag stays in
/// the file it began in, so ⌘A and ⌘C mean that file's text. The selection is two points, and only the rows on screen
/// are told of it, so a diff of tens of thousands of lines selects as fast as a short one.
extension DiffController {
    /// The line at `row` that text can be selected in: not a hunk's heading, a note or a file's.
    func selectableLine(_ row: Int) -> DiffLine? {
        switch rows[safe: row] {
        case .line(_, let line)? where line.kind != .hunk: return line
        // Side by side, only the side being selected on: the other may be missing, or another line.
        case .pair(_, let old, let new)?: return textSide == .old ? old : new
        default: return nil
        }
    }

    /// The offset in `line`'s text nearest `x`, in the table's points: past the gutter, or side by side past the
    /// gutter of the side being selected on.
    func offset(in line: DiffLine, atTableX x: CGFloat) -> Int {
        guard look.split else { return LineCell.offset(in: line, at: x) }
        return LineCell.offset(in: line, at: x - (textSide == .new ? half : 0), textX: LineCell.splitTextX)
    }

    /// Where the code of `row` starts in the table, for a driven press to land on it.
    func textX(at row: Int) -> CGFloat {
        guard look.split else { return LineCell.textX }
        return (textSide == .new ? half : 0) + LineCell.splitTextX
    }

    /// The rows of the file holding `row`: from its heading to the next file's.
    func fileRows(around row: Int) -> Range<Int> {
        var start = min(max(row, 0), rows.count - 1)
        while start > 0, !isFile(start) { start -= 1 }
        var end = start + 1
        while end < rows.count, !isFile(end) { end += 1 }
        return start..<end
    }

    private func isFile(_ row: Int) -> Bool {
        if case .file = rows[row] { true } else { false }
    }

    /// The text point nearest `point` in the table, kept within the file of `within`: on a row with no text it's the
    /// end of the line before, going down from the anchor, or the start of the line after, going up.
    func textPoint(at point: NSPoint, within anchor: TextPoint?) -> TextPoint? {
        guard !rows.isEmpty else { return nil }
        var row = table.row(at: point)
        if row < 0 { row = point.y < 0 ? 0 : rows.count - 1 }
        if let anchor {
            let file = fileRows(around: anchor.row)
            if row < file.lowerBound { return firstPoint(in: file) }
            if row >= file.upperBound { return lastPoint(in: file) }
        }
        if let line = selectableLine(row) {
            return TextPoint(row: row, offset: offset(in: line, atTableX: point.x))
        }
        let down = anchor.map { row > $0.row } ?? true
        if down {
            let before = stride(from: row, through: 0, by: -1).first { selectableLine($0) != nil }
            if let before, anchor.map({ before >= fileRows(around: $0.row).lowerBound }) ?? true {
                return TextPoint(row: before, offset: selectableLine(before)!.text.utf16.count)
            }
        }
        let after = (row..<rows.count).first { selectableLine($0) != nil }
        return after.map { TextPoint(row: $0, offset: 0) }
    }

    private func firstPoint(in file: Range<Int>) -> TextPoint? {
        file.first { selectableLine($0) != nil }.map { TextPoint(row: $0, offset: 0) }
    }

    private func lastPoint(in file: Range<Int>) -> TextPoint? {
        file.last { selectableLine($0) != nil }.map { TextPoint(row: $0, offset: selectableLine($0)!.text.utf16.count) }
    }

    /// Selects from `anchor` to `head`, telling the rows on screen.
    func selectText(_ selection: TextSelection?) {
        let before = textSelection
        textSelection = selection
        if selection == nil || dragging { selectionBar.hide() }
        var touched = IndexSet()
        for changed in [before, selection].compactMap({ $0 }) {
            touched.insert(integersIn: changed.start.row...changed.end.row)
        }
        let visible = table.rows(in: table.visibleRect)
        for row in touched where visible.contains(row) {
            guard let cell = table.view(atColumn: 0, row: row, makeIfNecessary: false) as? LineCell else { continue }
            cell.selectionSide = textSide
            cell.selection = selected(in: row)
        }
    }

    /// The part of `row` to draw selected.
    func selected(in row: Int) -> (Range<Int>, throughEnd: Bool)? {
        guard let selection = textSelection, let line = selectableLine(row) else { return nil }
        return selection.range(in: row, length: line.text.utf16.count)
    }

    /// The selected text as written: each line's part, without numbers or marks, one line to a line.
    var selectedText: String? {
        guard let selection = textSelection, !selection.isEmpty else { return nil }
        var lines: [String] = []
        for row in selection.start.row...selection.end.row {
            guard let line = selectableLine(row), let (range, _) = selection.range(in: row, length: line.text.utf16.count)
            else { continue }
            lines.append((line.text as NSString).substring(with: NSRange(location: range.lowerBound,
                                                                         length: range.count)))
        }
        return lines.joined(separator: "\n")
    }

    /// Selects every line of the file being read: the selection's, the selected row's, or the one at the top.
    func selectAllText() {
        let row = textSelection?.head.row ?? (table.selectedRow >= 0 ? table.selectedRow
            : table.rows(in: table.visibleRect).location)
        guard rows.indices.contains(row) else { return }
        let file = fileRows(around: row)
        guard let first = firstPoint(in: file), let last = lastPoint(in: file) else { return }
        selectText(TextSelection(anchor: first, head: last))
    }

    /// Copies the selected text, or with none the selected lines whole.
    func copyText() {
        if let text = selectedText {
            DiffPasteboard.put(text)
        } else {
            copySelection()
        }
    }

    /// Keeps the selection on its lines when a row is put in or taken out above them, as the note composer is.
    func shiftSelection(from row: Int, by count: Int) {
        guard var selection = textSelection else { return }
        if selection.anchor.row >= row { selection.anchor.row += count }
        if selection.head.row >= row { selection.head.row += count }
        textSelection = selection
    }

    // MARK: The mouse

    /// A press in the code column starts a selection, selecting the row too so a note can be written on it. Two
    /// presses select a word and three the line, as text does; Shift extends what's selected. A press elsewhere is the
    /// table's.
    func textMouseDown(at point: NSPoint, clicks: Int, extending: Bool) -> Bool {
        let row = table.row(at: point)
        // Side by side, a press picks the side, unless it extends a selection already on one.
        if look.split, !(extending && textSelection != nil) {
            let side: DiffSide = point.x < half ? .old : .new
            if side != textSide {
                selectText(nil)
                textSide = side
            }
        }
        let gutter = look.split ? (textSide == .new ? half : 0) + Metrics.splitGutter : Metrics.gutter
        guard point.x >= gutter, let line = selectableLine(row) else {
            selectText(nil)
            return false
        }
        table.window?.makeFirstResponder(table)
        let offset = offset(in: line, atTableX: point.x)
        let here = TextPoint(row: row, offset: offset)
        switch clicks {
        case 2:
            let word = LineCell.word(in: line, at: offset)
            selectText(TextSelection(anchor: TextPoint(row: row, offset: word.lowerBound),
                                     head: TextPoint(row: row, offset: word.upperBound)))
        case 3...:
            selectText(TextSelection(anchor: TextPoint(row: row, offset: 0),
                                     head: TextPoint(row: row, offset: line.text.utf16.count)))
        default:
            if extending, let anchor = textSelection?.anchor,
               let head = textPoint(at: point, within: anchor) {
                selectText(TextSelection(anchor: anchor, head: head))
            } else {
                selectText(TextSelection(anchor: here, head: here))
                table.selectRowIndexes([row], byExtendingSelection: false)
            }
        }
        dragging = true
        return true
    }

    func textMouseDragged(_ event: NSEvent) {
        guard dragging, textSelection != nil else { return }
        lastDrag = event
        table.autoscroll(with: event)
        drag(to: event)
        // Held beyond the top or bottom, the view keeps scrolling while the mouse is still.
        if scrollTimer == nil {
            scrollTimer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self, let event = self.lastDrag else { return }
                    if self.table.autoscroll(with: event) { self.drag(to: event) }
                }
            }
        }
    }

    private func drag(to event: NSEvent) {
        guard let anchor = textSelection?.anchor else { return }
        let point = table.convert(event.locationInWindow, from: nil)
        if let head = textPoint(at: point, within: anchor) {
            selectText(TextSelection(anchor: anchor, head: head))
        }
    }

    func textMouseUp() {
        dragging = false
        lastDrag = nil
        scrollTimer?.invalidate()
        scrollTimer = nil
        showSelectionBar()
    }

    /// Shows the shared `FloatingSelectionBar` directly above the highlighted code in `DiffView`.
    func showSelectionBar() {
        guard let selection = textSelection, !selection.isEmpty, selectedText != nil else {
            selectionBar.hide()
            return
        }
        let startRow = selection.start.row
        let rowRect = table.rect(ofRow: startRow)
        let line = selectableLine(startRow)
        let anchorX = textX(at: startRow) + CGFloat(selection.start.offset) * Metrics.character
        let anchor = NSRect(x: anchorX, y: rowRect.minY, width: max(80, CGFloat(selection.end.offset - selection.start.offset) * Metrics.character), height: rowRect.height)

        var actions: [SelectionAction] = [
            SelectionAction(id: "copy", symbol: "doc.on.doc", help: "Copy selected code") { [weak self] in
                self?.copyText()
                self?.selectText(nil)
            },
            SelectionAction(id: "note", symbol: "text.bubble", help: "Add note on this line", tint: RedPenTheme.vermilion, dividerBefore: true) { [weak self] in
                guard let self else { return }
                let row = selection.end.row
                self.selectText(nil)
                self.compose(at: row)
            },
        ]
        if notes.canSuggest, line?.new != nil {
            actions.append(SelectionAction(id: "suggest", symbol: "bolt.fill", help: "Suggest a change", tint: RedPenTheme.tourInk) { [weak self] in
                guard let self else { return }
                let row = selection.end.row
                self.selectText(nil)
                self.table.selectRowIndexes([row], byExtendingSelection: false)
                self.compose(.line, suggesting: true)
            })
        }
        let profiles = NativeState.shared.stored.agentProfiles
        let explainItems: [SelectionMenuItem] = profiles.isEmpty ? [] : (
            [SelectionMenuItem(id: "default", title: "Explain (Default)") { [weak self] in
                self?.explainSelection(profile: nil)
            }]
            + profiles.map { profile in
                SelectionMenuItem(id: profile.id, title: "Explain with \(profile.name)") { [weak self] in
                    self?.explainSelection(profile: profile)
                }
            }
        )
        actions.append(SelectionAction(
            id: "explain", symbol: "sparkles", help: "Explain with Agent", tint: .purple,
            dividerBefore: true, menuItems: explainItems
        ) { [weak self] in
            self?.explainSelection()
        })
        selectionBar.show(in: table, above: anchor, visible: table.visibleRect, actions: actions) { [weak self] in
            self?.selectText(nil)
        }
    }

    /// Sends the currently selected code to the Agent to explain, then clears the selection.
    func explainSelection(profile: NativeState.AgentProfile? = nil) {
        guard let selection = textSelection, let text = selectedText, !text.isEmpty else { return }
        let path = rows[safe: selection.start.row]?.path
        let nums = (selection.start.row...selection.end.row).compactMap { row -> UInt32? in
            guard let line = selectableLine(row) else { return nil }
            return line.new ?? line.old
        }
        let range: ClosedRange<UInt32>? = if let first = nums.first, let last = nums.last {
            min(first, last)...max(first, last)
        } else {
            nil
        }
        selectText(nil)
        explain(text, path, range, profile)
    }
}
