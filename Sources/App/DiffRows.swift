import AppKit

/// Which side of a side-by-side row: the removed lines' on the left, the added lines' on the right.
enum DiffSide: Equatable {
    case old, new
}

/// A line of a file, by its numbers, to find it again once the rows are made anew.
struct LineKey: Hashable {
    var path: String
    var old: UInt32?
    var new: UInt32?

    init(_ path: String, _ line: DiffLine) {
        self.path = path
        old = line.old
        new = line.new
    }

    func matches(_ path: String, _ line: DiffLine?) -> Bool {
        guard let line else { return false }
        return path == self.path && line.old == old && line.new == new
    }
}

/// Makes the diff's rows from the changes and how they're shown. Kept apart from the table so a diff of tens of
/// thousands of lines is gone through once, in order, with nothing measured or drawn.
@MainActor enum DiffRows {
    /// Unchanged lines kept on each side of a change when the rest of a whole file is folded, as git's diff keeps.
    static let context = 3
    /// The fewest unchanged lines folded away: fewer are shown, since the fold would take as much room.
    static let leastFold = 4

    static func make(_ changes: Changes, look: RowsLook, unfolded: Set<LineKey>) -> (rows: [DiffRow], longest: Int) {
        var rows: [DiffRow] = []
        rows.reserveCapacity(changes.files.reduce(changes.files.count) { $0 + $1.lines.count })
        var longest = 0
        let notesShown = changes.notes.filter { note in
            !look.hidden.contains(note.kind == .house ? .house : .notes) && (look.oldSideMarks || !note.oldSide)
        }
        let commentsShown = look.hidden.contains(.forge) ? []
            : changes.comments.filter { look.oldSideMarks || !$0.oldSide }
        var notes = Dictionary(grouping: notesShown, by: \.path)
        var comments = Dictionary(grouping: commentsShown, by: \.path)
        var house = look.hidden.contains(.house) ? [:] : Dictionary(grouping: changes.house, by: \.path)
        let pinned = look.hidden.contains(.tour) ? nil : look.pinned
        for file in changes.files {
            let viewed = changes.viewed.contains(file.path)
            rows.append(.file(file, viewed: viewed))
            // A Viewed file is folded to its heading, as read; its notes wait until it's unfolded.
            if viewed { continue }
            let path = file.path
            var stop = pinned?.path == path ? pinned : nil
            if let whole = stop, whole.line == nil {
                rows.append(.stop(whole))
                stop = nil
            }
            // A House note on the whole file is under its heading.
            rows += (house[path] ?? []).filter { $0.line == nil }.map(DiffRow.house)
            house[path]?.removeAll { $0.line == nil }
            for line in file.lines { longest = max(longest, LineCell.columns(of: line.text)) }

            /// The notes, comments and pinned stop on `line`, each placed once.
            func marks(under line: DiffLine) -> [DiffRow] {
                let isHere = { (onOld: Bool, number: UInt32) in
                    (onOld ? line.old : line.new) == number
                        && (onOld ? line.new == nil || line.kind == .context : true)
                }
                var found: [DiffRow] = []
                let said = comments[path].map { $0.filter { isHere($0.oldSide, $0.line) } } ?? []
                let written = notes[path].map { $0.filter { isHere($0.oldSide, $0.line) } } ?? []
                if !said.isEmpty || !written.isEmpty {
                    // Each thread together: a comment with the Answers to it, a note with its replies.
                    found += threaded(said, written)
                    comments[path]?.removeAll { comment in said.contains(comment) }
                    notes[path]?.removeAll { note in written.contains { $0.id == note.id } }
                }
                if let files = house[path], !files.isEmpty {
                    let here = files.filter { $0.line.map { isHere(false, $0) } == true }
                    if !here.isEmpty {
                        found += here.map(DiffRow.house)
                        house[path]?.removeAll { here.contains($0) }
                    }
                }
                if let pin = stop, let number = pin.line, isHere(pin.oldSide, number) {
                    found.append(.stop(pin))
                    stop = nil
                }
                return found
            }

            let shown = shownLines(file, look: look, unfolded: unfolded,
                                   marked: markedLines(path, notes: notes[path] ?? [], comments: comments[path] ?? [],
                                                       house: house[path] ?? [], stop: stop))
            if look.split {
                var removed: [DiffLine] = []
                var added: [DiffLine] = []
                func flush() {
                    for at in 0..<max(removed.count, added.count) {
                        let (old, new) = (removed[safe: at], added[safe: at])
                        rows.append(.pair(path: path, old: old, new: new))
                        if let old { rows += marks(under: old) }
                        if let new { rows += marks(under: new) }
                    }
                    removed.removeAll(keepingCapacity: true)
                    added.removeAll(keepingCapacity: true)
                }
                for item in shown {
                    switch item {
                    case .line(let line) where line.kind == .removed:
                        // A removed line after added ones starts another change.
                        if !added.isEmpty { flush() }
                        removed.append(line)
                    case .line(let line) where line.kind == .added:
                        added.append(line)
                    case .line(let line):
                        flush()
                        if line.kind == .hunk {
                            rows.append(.line(path: path, line))
                        } else {
                            rows.append(.pair(path: path, old: line, new: line))
                            rows += marks(under: line)
                        }
                    case .fold(let lines):
                        flush()
                        rows.append(.fold(path: path, lines))
                    }
                }
                flush()
            } else {
                for item in shown {
                    switch item {
                    case .line(let line):
                        rows.append(.line(path: path, line))
                        rows += marks(under: line)
                    case .fold(let lines):
                        rows.append(.fold(path: path, lines))
                    }
                }
            }
        }
        return (rows, longest)
    }

    private enum Shown {
        case line(DiffLine)
        case fold([DiffLine])
    }

    /// The lines with something on them, by side and number, which stay out of folds.
    private static func markedLines(
        _ path: String, notes: [DiffNote], comments: [ForgeComment], house: [HouseFile], stop: PinnedStop?
    ) -> (old: Set<UInt32>, new: Set<UInt32>) {
        var marked = (old: Set<UInt32>(), new: Set<UInt32>(house.compactMap(\.line)))
        for (oldSide, line) in notes.map({ ($0.oldSide, $0.line) }) + comments.map({ ($0.oldSide, $0.line) }) {
            if oldSide { marked.old.insert(line) } else { marked.new.insert(line) }
        }
        if let stop, let line = stop.line {
            if stop.oldSide { marked.old.insert(line) } else { marked.new.insert(line) }
        }
        return marked
    }

    /// A file's lines as shown: every one, or once it's whole, its unchanged lines away from the changes folded,
    /// unless they have something on them or were unfolded. A whole file's one heading says nothing, so it's left out.
    private static func shownLines(
        _ file: DiffFile, look: RowsLook, unfolded: Set<LineKey>, marked: (old: Set<UInt32>, new: Set<UInt32>)
    ) -> [Shown] {
        let lines = file.lines
        guard look.folds, !look.wholeFiles else { return lines.map(Shown.line) }
        let hunks = lines.reduce(0) { $0 + ($1.kind == .hunk ? 1 : 0) }
        let anchor = { (line: DiffLine) -> Bool in
            switch line.kind {
            case .added, .removed: return true
            case .hunk: return false
            case .context:
                return line.new.map(marked.new.contains) == true || line.old.map(marked.old.contains) == true
                    || unfolded.contains(LineKey(file.path, line))
            }
        }
        // How far each line is from the nearest change or marked line, looking back and then ahead.
        var near = [Bool](repeating: false, count: lines.count)
        var last = Int.min / 2
        for at in lines.indices {
            if anchor(lines[at]) { last = at }
            near[at] = at - last <= context
        }
        last = Int.max / 2
        for at in lines.indices.reversed() {
            if anchor(lines[at]) { last = at }
            near[at] = near[at] || last - at <= context
        }
        var shown: [Shown] = []
        var at = 0
        while at < lines.count {
            let line = lines[at]
            if line.kind == .hunk {
                if hunks > 1 { shown.append(.line(line)) }
                at += 1
                continue
            }
            if near[at] || line.kind != .context {
                shown.append(.line(line))
                at += 1
                continue
            }
            var end = at
            while end < lines.count, !near[end], lines[end].kind == .context { end += 1 }
            if end - at >= leastFold {
                shown.append(.fold(Array(lines[at..<end])))
            } else {
                shown += lines[at..<end].map(Shown.line)
            }
            at = end
        }
        return shown
    }
}

/// Unchanged lines folded away, as one row saying how many; a click shows them.
final class FoldCell: NSView {
    var count = 0 { didSet { needsDisplay = true; setAccessibilityLabel("\(count) unchanged lines, folded") } }
    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.systemBlue.withAlphaComponent(0.05).setFill()
        bounds.fill(using: .sourceOver)
        NSColor.separatorColor.withAlphaComponent(0.5).setFill()
        NSRect(x: 0, y: 0, width: bounds.width, height: 1).fill()
        NSRect(x: 0, y: bounds.height - 1, width: bounds.width, height: 1).fill()
        let words = NSAttributedString(string: "⋯  \(count) unchanged lines", attributes: [
            .font: NSFont.systemFont(ofSize: 11, weight: .medium), .foregroundColor: NSColor.secondaryLabelColor,
        ])
        words.draw(at: NSPoint(x: Metrics.gutter - 20, y: (bounds.height - words.size().height) / 2))
    }
}

extension DiffRow {
    /// The line a note on this row is written on: a unified row's, or a side-by-side row's on `side`, else its other.
    func line(on side: DiffSide) -> DiffLine? {
        switch self {
        case .line(_, let line): line
        case .pair(_, let old, let new): side == .old ? old ?? new : new ?? old
        default: nil
        }
    }

    /// Whether the row holds a line that was removed or added.
    var isChange: Bool {
        switch self {
        case .line(_, let line): line.kind == .added || line.kind == .removed
        case .pair(_, let old, let new):
            [old, new].contains { $0?.kind == .added || $0?.kind == .removed }
        default: false
        }
    }

    /// Whether the row holds the line `key` names.
    func holds(_ key: LineKey) -> Bool {
        switch self {
        case .line(let path, let line): key.matches(path, line)
        case .pair(let path, let old, let new): key.matches(path, old) || key.matches(path, new)
        default: false
        }
    }
}
