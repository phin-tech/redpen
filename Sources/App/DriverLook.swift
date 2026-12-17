import AppKit

/// The driver's steps for how the diff looks (`DiffLook.swift`, `DiffRows.swift`). A clone the steps name is one of the
/// drive's own, made by `scripts/look-fixture`; nothing of Sam's is read.
///
/// - `look-clones <folder>`: where the drive may find clones, in place of Settings'.
/// - `look-head <clone> <rev>`: the selected pull request's head is that commit of the clone, in place of its Forge's.
/// - `look-seen <clone> <rev>`: notes the selected pull request's changes as last looked at with that commit as head.
/// - `look-split <on|off>`, `look-whole <on|off>`: as View's Side by Side and Show Whole Files.
/// - `look-since`: as View's Show Only What's New, waiting for the diff it gives.
/// - `look-layer <notes|forge|house|tour> <on|off>`, `look-show-all`: as View › On the Diff.
/// - `look-pin <path>:<line> <words>`: pins a tour stop there, as going to it from the tour does.
/// - `look-unfold <n>`: clicks the `n`th fold, from 1. `look-select-fold <n>`: selects it, for Return or n. `look-wide`: waits for the whole files to be read.
///   `look-widen`: reads them now, as showing the changes does, for clones given after.
/// - `look-state`: the diff's rows, folds and look, on stderr.
/// - `expect-look-folds <n>`, `expect-look-wide <yes|no>`, `expect-look-since <none|new|only>`,
///   `expect-look-marks <n>` (notes, comments and stops on the diff), `expect-look-split <yes|no>`,
///   `expect-look-composer <yes|no>` (the box for a note open).
extension Driver.Probe {
    func lookStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let words = rest.split(separator: " ", maxSplits: 1).map(String.init)
        switch word {
        case "look-clones":
            DrivenLook.clones = [rest]
            return true
        case "look-head", "look-seen":
            guard words.count == 2, let commit = revision(words[1], in: words[0]) else {
                return fail("\(word) wants a clone and a revision it has")
            }
            if word == "look-head" {
                DrivenLook.head = commit
            } else {
                guard let key = model.pull?.key, let engine = model.engine else { return fail("nothing selected") }
                _ = try? await engine.seeChanges(key, head: commit)
            }
            say("\(word): \(shortCommit(commit))")
            return true
        case "look-split":
            model.diff.split = rest == "on"
        case "look-whole":
            model.diff.wholeFiles = rest == "on"
        case "look-since":
            let was = model.changes?.version
            AppCommands.run("diff.since", model)
            for _ in 0..<100 where model.changes?.version == was && model.changes?.look.said?.hasPrefix("A ") != true {
                try? await Task.sleep(for: .milliseconds(50))
            }
        case "look-layer":
            guard words.count == 2, let layer = DiffLayer(rawValue: words[0]) else { return fail("no layer \(rest)") }
            if model.diff.hidden.contains(layer) == (words[1] == "on") { AppCommands.run("diff.show-\(layer)", model) }
        case "look-show-all":
            AppCommands.run("diff.show-all", model)
        case "look-pin":
            let parts = words.first?.split(separator: ":") ?? []
            guard parts.count == 2, let line = UInt32(parts[1]) else { return fail("look-pin wants path:line words") }
            model.diff.pinned = PinnedStop(number: 1, path: String(parts[0]), line: line, oldSide: false,
                                           title: words.count > 1 ? words[1] : "A stop", body: "Read this first.")
        case "look-unfold":
            guard let diff = controller(in: window), let n = Int(rest) else { return fail("no diff shown") }
            let folds = diff.rows.indices.filter { if case .fold = diff.rows[$0] { true } else { false } }
            guard folds.indices.contains(n - 1) else { return fail("no fold \(rest) of \(folds.count)") }
            diff.unfold(folds[n - 1])
        case "look-select-fold":
            guard let diff = controller(in: window), let n = Int(rest) else { return fail("no diff shown") }
            let folds = diff.rows.indices.filter { if case .fold = diff.rows[$0] { true } else { false } }
            guard folds.indices.contains(n - 1) else { return fail("no fold \(rest) of \(folds.count)") }
            diff.table.selectRowIndexes([folds[n - 1]], byExtendingSelection: false)
            window.makeFirstResponder(diff.table)
        case "look-widen":
            await model.widen()
        case "look-wide":
            for _ in 0..<200 where model.changes?.look.wide == nil {
                try? await Task.sleep(for: .milliseconds(50))
            }
            if model.changes?.look.wide == nil { return fail("the whole files weren't read") }
        case "look-state":
            let diff = controller(in: window)
            say("look: \(diff?.rows.count ?? 0) rows, \(diff?.folds ?? 0) folds, split \(model.diff.split), "
                + "whole \(model.diff.wholeFiles), wide \(model.changes?.look.wide != nil), "
                + "since \(model.changes?.look.since.map(shortCommit) ?? "none"), "
                + "hidden \(model.diff.hidden.map(\.rawValue).sorted())")
        case "expect-look-folds":
            let folds = controller(in: window)?.folds ?? -1
            check(folds == Int(rest), "\(folds) folds, expected \(rest)")
        case "expect-look-wide":
            let wide = model.changes?.look.wide != nil ? "yes" : "no"
            check(wide == rest, "whole files \(wide), expected \(rest)")
        case "expect-look-since":
            let look = model.changes?.look
            let since = look?.sincePatch != nil ? "only" : look?.since != nil ? "new" : "none"
            check(since == rest, "since \(since), expected \(rest)\(look?.said.map { ": \($0)" } ?? "")")
        case "expect-look-marks":
            let marks = controller(in: window)?.rows.reduce(0) { count, row in
                switch row {
                case .note, .comment, .stop: count + 1
                default: count
                }
            } ?? -1
            check(marks == Int(rest), "\(marks) marks on the diff, expected \(rest)")
        case "expect-look-composer":
            let open = controller(in: window)?.rows.contains { if case .composer = $0 { true } else { false } } == true
            check((open ? "yes" : "no") == rest, "a note being written \(open ? "yes" : "no"), expected \(rest)")
        case "expect-look-split":
            let split = controller(in: window)?.rows.contains { if case .pair = $0 { true } else { false } } == true
            check((split ? "yes" : "no") == rest, "side by side \(split ? "yes" : "no"), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        // The diff makes its rows as SwiftUI next draws it.
        try? await Task.sleep(for: .seconds(0.3))
        return true
    }

    private func controller(in window: NSWindow) -> DiffController? {
        func find(_ view: NSView) -> DiffTable? {
            if let table = view as? DiffTable { return table }
            // A loop, not `lazy.compactMap(find).first`, which finds the table twice at every level on its way down.
            for subview in view.subviews {
                if let table = find(subview) { return table }
            }
            return nil
        }
        return window.contentView.flatMap(find)?.delegate as? DiffController
    }

    /// The commit `revision` names in the clone at `folder`.
    private func revision(_ revision: String, in folder: String) -> String? {
        let git = Process()
        git.executableURL = URL(filePath: "/usr/bin/git")
        git.arguments = ["-C", folder, "rev-parse", "--verify", "\(revision)^{commit}"]
        let out = Pipe()
        git.standardOutput = out
        git.standardError = FileHandle.nullDevice
        guard (try? git.run()) != nil else { return nil }
        git.waitUntilExit()
        let said = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return git.terminationStatus == 0 && !said.isEmpty ? said : nil
    }
}
