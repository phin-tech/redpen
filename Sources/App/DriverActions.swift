import AppKit
import SwiftUI

/// The driver's steps for actions on the Forge and the Checks view. A driven run never reaches a Forge: actions are
/// refused before the engine's asked, and checks and logs come from fixture files.
///
/// - `forge <what>`: on the selected pull request, as its On the Forge item does. Sheets: `comment`, `approve`,
///   `request-changes`, `close`, `reviewers`, `add-labels`, `remove-labels`. Confirmations: `squash`, `merge`,
///   `rebase`, `when-ready`. At once: `reopen`, `update-branch`, `ready`, `draft`.
/// - `forge-fill <words>`: the sheet's field. `forge-send`: its default button. `forge-confirm`: the confirmation's.
///   `forge-cancel`, `forge-dismiss` (the alert). `forge-shot <png>`: the sheet or confirmation over the window.
/// - `expect-forge-asking <sheet|merge name|none>`, `expect-forge-said <words>` (why it wasn't done),
///   `expect-forge-done <none|words>`.
/// - `checks-fixture <json>` (a list of `name`, `state`, `said`, `url`, `output`, `job`), `checks-log-fixture <file>`,
///   `checks-select <n>`, `checks-read-log`; `expect-checks <n>`, `expect-checks-log <words>`,
///   `expect-checks-error <words>`.
extension Driver.Probe {
    func forgeStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        switch word {
        case "forge":
            guard let pull = model.pull else { return fail("nothing selected to act on") }
            let actions: [String: ForgeAction] = [
                "reopen": .reopen, "update-branch": .updateBranch, "ready": .readyForReview, "draft": .convertToDraft,
            ]
            if let ask = ForgeAsk(rawValue: rest) {
                model.ask(ask, about: pull)
            } else if let merge = ForgeMerge(rawValue: rest) {
                model.confirm(merge, of: pull)
            } else if let action = actions[rest] {
                await model.act(action, on: pull)
            } else {
                return fail("no Forge action \(rest)")
            }
            try? await Task.sleep(for: .seconds(1))
        case "forge-fill":
            model.forge.text = rest
            try? await Task.sleep(for: .seconds(0.3))
        case "forge-send":
            await model.sendAsked()
            try? await Task.sleep(for: .seconds(0.5))
        case "forge-confirm":
            await model.sendConfirmed()
            try? await Task.sleep(for: .seconds(1))
        case "forge-cancel":
            model.cancelForge()
            try? await Task.sleep(for: .seconds(1))
        case "forge-dismiss":
            model.forge.problem = nil
            try? await Task.sleep(for: .seconds(0.5))
        case "forge-shot":
            // A sheet is the window's; a confirmation may be a window of its own over it.
            let over = window.attachedSheet ?? NSApp.windows.first {
                $0 != window && $0.isVisible && $0.sheetParent == window
            }
            guard let over else { return fail("nothing over the window to shoot") }
            over.contentView?.layoutSubtreeIfNeeded()
            over.display()
            try? await Task.sleep(for: .seconds(0.5))
            snapshot(over, to: rest)
        case "expect-forge-asking":
            let asking = model.forge.asking.map(\.rawValue) ?? model.forge.confirming.map(\.rawValue) ?? "none"
            check(asking == rest, "asking \(asking), expected \(rest)")
        case "expect-forge-said":
            let said = model.forge.problem ?? "nothing"
            check(said.contains(rest), "said \(said), expected \(rest)")
        case "expect-forge-done":
            let done = model.forge.done ?? "none"
            check(done.contains(rest), "done \(done), expected \(rest)")
        case "checks-fixture":
            model.checks.fixture = rest
            try? await Task.sleep(for: .seconds(0.5))
        case "checks-log-fixture":
            model.checks.logFixture = rest
        case "checks-select":
            guard let at = Int(rest), model.checks.rows.indices.contains(at - 1) else { return fail("no check \(rest)") }
            model.checks.selected = at - 1
            try? await Task.sleep(for: .seconds(0.3))
        case "checks-read-log":
            await model.readLog()
            try? await Task.sleep(for: .seconds(0.3))
        case "expect-checks":
            let rows = model.checks.rows.count
            check(rows == Int(rest), "\(rows) checks, expected \(rest)")
        case "expect-checks-log":
            let log = model.checks.selected.flatMap { model.checks.logs[$0] } ?? ""
            check(log.contains(rest), "the log has \(rest.debugDescription)")
        case "expect-checks-error":
            let error = model.checks.logError ?? model.checks.error ?? "nothing"
            check(error.contains(rest), "said \(error), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    private func snapshot(_ window: NSWindow, to path: String) {
        guard let view = window.contentView?.superview,
              let image = view.bitmapImageRepForCachingDisplay(in: view.bounds)
        else { return check(false, "couldn't draw \(path)") }
        view.cacheDisplay(in: view.bounds, to: image)
        do {
            try image.representation(using: .png, properties: [:])?.write(to: URL(filePath: path))
        } catch {
            check(false, "couldn't save \(path): \(error)")
        }
    }
}
