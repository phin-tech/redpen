import AppKit

/// The driver's steps for Review a Pull Request… (`Picks.swift`). A hidden run never asks a Forge, so `pick-send` is
/// refused there and `pick-made-up` feeds a pull request in its place; in a live run (`scripts/live`) `pick-send`
/// fetches it.
///
/// - `pick-paste <text>`: copies `text` to the driver's own pasteboard, which the sheet is filled from.
/// - `pick-ask`: runs Review a Pull Request… as its menu item would. `pick-fill <text>`: the sheet's field.
///   `pick-send`: its Review button. `pick-cancel`: its Cancel.
/// - `pick-made-up <open|closed|merged> <owner/name#n> <title…>`: picks one made up, as fetched in that state.
/// - `pick-select <n>`: selects the row of pull request number `n`. `pick-stop`: Stop Reviewing, on the selected row.
/// - `expect-pick-text <text|empty>`, `expect-pick-said <words>` (the sheet's problem), `expect-pick-sheet
///   <shown|none>`, `expect-pick-state <open|closed|merged>` (the selected row's), `expect-picked <n>` (rows in Picked).
extension Driver.Probe {
    func pickStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        switch word {
        case "pick-paste":
            let board = PickPasteboard.board
            board.clearContents()
            board.setString(rest, forType: .string)
        case "pick-ask":
            guard let command = AppCommands.command("queue.pick") else { return fail("no command queue.pick") }
            command.perform(in: CommandContext(model: model))
            try? await Task.sleep(for: .seconds(1))
        case "pick-fill":
            model.picks.text = rest
            try? await Task.sleep(for: .seconds(0.3))
        case "pick-send":
            await model.sendPick()
            try? await Task.sleep(for: .seconds(1))
        case "pick-cancel":
            model.cancelPick()
            try? await Task.sleep(for: .seconds(1))
        case "pick-made-up":
            let words = rest.split(separator: " ", maxSplits: 2).map(String.init)
            guard words.count == 3, let state = state(words[0]) else {
                return fail("pick-made-up <open|closed|merged> <owner/name#n> <title>")
            }
            await model.pickMadeUp(words[1], title: words[2], state: state)
            if let problem = model.picks.problem { return fail("not picked: \(problem)") }
            try? await Task.sleep(for: .seconds(0.5))
        case "pick-select":
            guard let number = UInt64(rest),
                  let row = model.sections.flatMap(\.pulls).first(where: { $0.number == number })
            else { return fail("no row #\(rest)") }
            model.selectedPull = row.key
            try? await Task.sleep(for: .seconds(0.3))
        case "pick-stop":
            guard let command = AppCommands.command("pull.stop-reviewing") else { return fail("no Stop Reviewing") }
            command.perform(in: CommandContext(model: model))
            try? await Task.sleep(for: .seconds(1))
        case "expect-pick-text":
            let text = model.picks.text.isEmpty ? "empty" : model.picks.text
            check(text == rest, "the sheet says \(text), expected \(rest)")
        case "expect-pick-said":
            let said = model.picks.problem ?? "nothing"
            check(said.contains(rest), "said \(said), expected \(rest)")
        case "expect-pick-sheet":
            let shown = model.picks.asking && window.attachedSheet != nil ? "shown" : "none"
            check(shown == rest, "sheet \(shown), expected \(rest)")
        case "expect-pick-state":
            guard let pull = model.pull else { return fail("nothing selected") }
            let state = "\(pull.state)"
            check(state == rest, "#\(pull.number) is \(state), expected \(rest)")
        case "expect-picked":
            let picked = model.count(.picked)
            check(picked == Int(rest), "\(picked) picked, expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    private func state(_ word: String) -> PullState? {
        switch word {
        case "open": .open
        case "closed": .closed
        case "merged": .merged
        default: nil
        }
    }
}
