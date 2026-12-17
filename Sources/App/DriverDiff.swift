import AppKit

/// The driver's steps for the diff itself. A place in it is `path:line:offset`: the line's new number, or `-n` for a
/// removed line's old one, and a UTF-16 offset into its text.
///
/// - `diff-select <from> <to>`: selects text as a drag would, through the diff's own selection.
/// - `diff-drag <from> <to>`: presses, drags and lets go, as mouse events sent to the window.
/// - `diff-click <place>` with `[2|3]` presses after it: a double or triple click.
/// - `diff-copy` and `diff-select-all`: Edit's Copy and Select All, sent to the focused view.
/// - `diff-move <next-change|previous-change|next-file|previous-file>`: as the View menu's items.
/// - `hide-whitespace <on|off>`: as the View menu's item, reading the changes again.
/// - `diff-state`: the rows, the selected row and the selected text, on stderr.
/// - `expect-copied <text>`: what the drive's own pasteboard holds; `\n` is a new line and `\t` a tab.
/// - `expect-diff-at <path:line|path|none>`: the selected row. `expect-diff-rows <n>`: the table's rows.
/// - `expect-diff-text <text|none>`: the selected text.
/// The view a driven press went to, which its drags and its release go to too.
@MainActor private var pressed: NSView?

extension Driver.Probe {
    func diffStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let words = rest.split(separator: " ").map(String.init)
        if word == "hide-whitespace" {
            await model.setHidesWhitespace(rest == "on")
            try? await Task.sleep(for: .seconds(0.5))
            return true
        }
        guard let table = diffTable(in: window), let diff = table.delegate as? DiffController else {
            return fail("no diff shown")
        }
        switch word {
        case "diff-select":
            guard words.count == 2, let from = place(words[0], diff), let to = place(words[1], diff)
            else { return fail("diff-select wants two places, path:line:offset") }
            diff.selectText(TextSelection(anchor: from, head: to))
        case "diff-drag":
            guard words.count == 2, let from = place(words[0], diff), let to = place(words[1], diff)
            else { return fail("diff-drag wants two places, path:line:offset") }
            // Scrolled to first and left to settle, since the press has to land where the line is drawn.
            table.scrollRowToVisible(from.row)
            try? await Task.sleep(for: .seconds(0.3))
            let points = [from, to].map { point(of: $0, diff, table) }
            send(.leftMouseDown, at: points[0], clicks: 1, to: window)
            for step in 1...4 {
                let between = NSPoint(x: points[0].x + (points[1].x - points[0].x) * CGFloat(step) / 4,
                                      y: points[0].y + (points[1].y - points[0].y) * CGFloat(step) / 4)
                send(.leftMouseDragged, at: between, clicks: 1, to: window)
            }
            send(.leftMouseUp, at: points[1], clicks: 1, to: window)
        case "diff-click":
            guard let at = words.first.flatMap({ place($0, diff) }) else { return fail("diff-click wants a place") }
            let clicks = words.count > 1 ? Int(words[1]) ?? 1 : 1
            table.scrollRowToVisible(at.row)
            try? await Task.sleep(for: .seconds(0.3))
            let spot = point(of: at, diff, table)
            for click in 1...clicks {
                send(.leftMouseDown, at: spot, clicks: click, to: window)
                send(.leftMouseUp, at: spot, clicks: click, to: window)
            }
        case "diff-copy", "diff-select-all":
            // As Edit's Copy and Select All send them, to whatever has the focus. A driven app is never active, so the
            // menus' own keys find no key window to send them to.
            let action = word == "diff-copy" ? #selector(NSText.copy(_:)) : #selector(NSResponder.selectAll(_:))
            let taker = window.firstResponder
            let started = ContinuousClock.now
            guard taker?.tryToPerform(action, with: nil) == true else {
                return fail("\(String(describing: taker)) took no \(action)")
            }
            say("\(word) in \(started.duration(to: .now))")
        case "diff-move":
            let moves: [String: DiffMove] = [
                "next-change": .nextChange, "previous-change": .previousChange,
                "next-file": .nextFile, "previous-file": .previousFile,
            ]
            guard let move = moves[rest] else { return fail("no move \(rest)") }
            diff.go(move)
        case "diff-state":
            say("diff: \(diff.rows.count) rows, at \(diff.selectionSaid), text "
                + (diff.selectedText.map { "“\(escaped($0))”" } ?? "none"))
        case "expect-copied":
            let copied = DiffPasteboard.shared.string(forType: .string) ?? ""
            let wanted = unescaped(rest)
            check(copied == wanted, "copied “\(escaped(copied))”, expected “\(escaped(wanted))”")
        case "expect-diff-at":
            check(diff.selectionSaid == rest, "at \(diff.selectionSaid), expected \(rest)")
        case "expect-diff-rows":
            check(diff.rows.count == Int(rest), "\(diff.rows.count) diff rows, expected \(rest)")
        case "expect-diff-text":
            let text = diff.selectedText ?? "none"
            check(text == unescaped(rest), "selected “\(escaped(text))”, expected “\(rest)”")
        default:
            return fail("no step \(word)")
        }
        try? await Task.sleep(for: .seconds(0.2))
        return true
    }

    private func diffTable(in window: NSWindow) -> DiffTable? {
        func find(_ view: NSView) -> DiffTable? {
            if let table = view as? DiffTable { return table }
            // A loop, not `lazy.compactMap(find).first`, which finds the table twice at every level on its way down.
            for subview in view.subviews {
                if let table = find(subview) { return table }
            }
            return nil
        }
        return window.contentView.flatMap(find)
    }

    /// The row and offset of `path:line:offset`.
    private func place(_ spec: String, _ diff: DiffController) -> TextPoint? {
        let parts = spec.split(separator: ":").map(String.init)
        guard parts.count == 3, let number = Int(parts[1]), let offset = Int(parts[2]) else { return nil }
        // Side by side, the place's sign picks the side too: a removed line's is the left.
        let row = diff.row(of: parts[0], UInt32(abs(number)), oldSide: number < 0)
        return row.map { TextPoint(row: $0, offset: offset) }
    }

    /// Where `place` is in the window, half a line down its row.
    private func point(of place: TextPoint, _ diff: DiffController, _ table: NSTableView) -> NSPoint {
        guard let line = diff.selectableLine(place.row) else { return .zero }
        let typeset = CTLineCreateWithAttributedString(LineCell.attributed(line))
        let x = diff.textX(at: place.row) + CTLineGetOffsetForStringIndex(typeset, place.offset, nil)
        let row = table.rect(ofRow: place.row)
        return table.convert(NSPoint(x: x, y: row.midY), to: nil)
    }

    /// Hands a mouse event to the view under it, as the window would. A driven window's app is never active, and an
    /// inactive window keeps a first click to itself, so the event goes to the view rather than through the window.
    private func send(_ type: NSEvent.EventType, at point: NSPoint, clicks: Int, to window: NSWindow) {
        guard let event = NSEvent.mouseEvent(
            with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: clicks,
            pressure: type == .leftMouseUp ? 0 : 1)
        else { return }
        if type == .leftMouseDown {
            pressed = window.contentView?.superview?.hitTest(point)
        }
        guard let view = pressed else { return say("nothing under \(point)") }
        switch type {
        case .leftMouseDown: view.mouseDown(with: event)
        case .leftMouseDragged: view.mouseDragged(with: event)
        default:
            view.mouseUp(with: event)
            pressed = nil
        }
    }

    private func escaped(_ text: String) -> String {
        text.replacingOccurrences(of: "\n", with: "\\n").replacingOccurrences(of: "\t", with: "\\t")
    }

    private func unescaped(_ text: String) -> String {
        text.replacingOccurrences(of: "\\n", with: "\n").replacingOccurrences(of: "\\t", with: "\t")
    }
}
