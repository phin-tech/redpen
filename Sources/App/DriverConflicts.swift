import AppKit

/// The driver's steps for conflicts in Local Changes' clone (`Conflicts.swift`), on the scratch clones
/// `scripts/local-fixture` makes. Choices, Continue, Skip and Abort are run with `run-command conflicts.…`, as their
/// menu items run them.
///
/// - `conflicts-open <folder>`: opens the clone's Local Changes and waits for its conflicts to be read.
/// - `conflicts-read`: reads them again. `conflicts-focus <path> <n|file>`: shows the `n`th conflict in `path`, or the
///   file as a whole.
/// - `conflicts-propose <path>|<hunk>|<choice>|<rationale>[|<lines>]`: proposes a resolution as an agent does, by
///   running Red Pen's own `redpen propose-resolution` on the drive's copy of the data (`REDPEN_BINARY`, else
///   the build's own), then reads the conflicts again. `\n` and `\t` in the lines are a new line and a tab.
/// - `conflicts-lines <lines>`: what the editor's Use These Lines would choose for the conflict shown.
/// - `conflicts-abort`: the abort confirmation's button.
/// - `expect-conflicts <heading|none>`, `expect-conflicts-chosen <n of m>`, `expect-conflicts-proposals <n>`,
///   `expect-conflicts-focus <path> <n|file>`, `expect-conflicts-said <words>`, `expect-conflicts-file <path> <text>`
///   (the file on disk holds it; `!text` that it doesn't), `expect-conflicts-dialog <shown|none>`,
///   `expect-conflicts-offscreen` (no window of the run, sheets and dialogs included, is on a screen).
extension Driver.Probe {
    func conflictsStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let conflicts = model.conflicts
        let words = rest.split(separator: " ").map(String.init)
        switch word {
        case "conflicts-open":
            model.open(folder: rest)
            for _ in 0..<100 where !(conflicts.folder == rest && conflicts.view != nil) {
                try? await Task.sleep(for: .milliseconds(50))
            }
            if conflicts.view == nil { return fail("no conflicts read in \(rest)") }
            try? await Task.sleep(for: .seconds(0.5))
        case "conflicts-read":
            guard let folder = conflicts.folder else { return fail("no clone open") }
            await model.readConflicts(folder)
        case "conflicts-focus":
            guard words.count == 2, let item = item(words[0], words[1]) else { return fail("no conflict \(rest)") }
            conflicts.focused = item.id
            try? await Task.sleep(for: .seconds(0.3))
        case "conflicts-propose":
            let parts = rest.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
            guard parts.count >= 4, let root = conflicts.view?.root, let data = ProcessInfo.processInfo
                .environment["REDPEN_DATA"]
            else { return fail("conflicts-propose <path>|<hunk>|<choice>|<rationale>[|<lines>], on a copy") }
            var arguments = ["propose-resolution", root, parts[0], parts[1], parts[2]]
            if parts[2] == "custom", parts.count > 4 { arguments.append(lines(parts[4])) }
            arguments.append(parts[3])
            guard let said = redpen(arguments, data: data) else { return fail("couldn't run redpen") }
            say("redpen said: \(said)")
            await model.readConflicts(conflicts.folder ?? root)
        case "conflicts-lines":
            guard let hunk = conflicts.current?.hunk, let path = conflicts.current?.file.path else {
                return fail("no conflict in a file shown")
            }
            model.useLines(ConflictEdit(fingerprint: hunk.fingerprint, path: path, text: lines(rest)))
        case "conflicts-abort":
            conflicts.confirmingAbort = false
            await model.abortConflicts()
        case "expect-conflicts":
            let heading = conflicts.shown(in: model) ? conflicts.view?.heading ?? "none" : "none"
            check(heading == rest, "conflicts \(heading), expected \(rest)")
        case "expect-conflicts-chosen":
            let chosen = "\(conflicts.decided) of \(conflicts.items.count)"
            check(chosen == rest, "\(chosen) chosen, expected \(rest)")
        case "expect-conflicts-proposals":
            let count = conflicts.view?.proposals.count ?? 0
            check(count == Int(rest), "\(count) proposals, expected \(rest)")
        case "expect-conflicts-focus":
            let wanted = words.count == 2 ? item(words[0], words[1])?.id : nil
            check(wanted != nil && conflicts.focused == wanted,
                  "showing \(conflicts.focused ?? "nothing"), expected \(rest)")
        case "expect-conflicts-said":
            let said = conflicts.said ?? "nothing"
            check(said.contains(rest), "said \(said), expected \(rest)")
        case "expect-conflicts-file":
            guard let folder = conflicts.folder, words.count >= 2 else { return fail("expect-conflicts-file <path> <text>") }
            var wanted = lines(words.dropFirst().joined(separator: " "))
            let absent = wanted.hasPrefix("!")
            if absent { wanted.removeFirst() }
            let text = (try? String(contentsOfFile: "\(folder)/\(words[0])", encoding: .utf8)) ?? ""
            check(text.contains(wanted) != absent, "\(words[0]) is “\(text)”, expected \(rest)")
        case "expect-conflicts-offscreen":
            // Sam works beside the drives: no window, sheet or dialog of a hidden run may reach a screen.
            // See-through windows count as off screen, as do zero-sized ones such as the status item's.
            let shown = NSApp.windows.filter { window in
                window.isVisible && window.alphaValue > 0 && window.frame.width > 0 && window.frame.height > 0
                    && NSScreen.screens.contains { $0.frame.intersects(window.frame) }
            }
            check(shown.isEmpty || Driver.inForeground,
                  "windows on screen: \(shown.map { "\($0.title) \($0.frame)" }), expected none")
        case "expect-conflicts-dialog":
            let shown = conflicts.confirmingAbort ? "shown" : "none"
            check(shown == rest, "abort dialog \(shown), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    /// The `n`th conflict (from 1) in `path`, or the file as a whole.
    private func item(_ path: String, _ which: String) -> ConflictItem? {
        let items = model.conflicts.items.filter { $0.file.path == path }
        if which == "file" { return items.first { $0.hunk == nil } }
        guard let n = Int(which), items.indices.contains(n - 1) else { return nil }
        return items[n - 1]
    }

    /// Runs Red Pen's own `redpen` on the drive's copy of the data, never on Red Pen's own, and says what it printed.
    private func redpen(_ arguments: [String], data: String) -> String? {
        let binary = ProcessInfo.processInfo.environment["REDPEN_BINARY"]
            ?? URL(filePath: FileManager.default.currentDirectoryPath)
                .appending(path: "ffi/target/release/redpen").standardized.path
        guard FileManager.default.isExecutableFile(atPath: binary) else { return nil }
        let process = Process()
        process.executableURL = URL(filePath: binary)
        process.arguments = arguments
        var environment = ProcessInfo.processInfo.environment
        environment["REDPEN_SETTINGS"] = "\(data)/settings.toml"
        environment["REDPEN_AGENT"] = "Drive"
        process.environment = environment
        let out = Pipe()
        process.standardOutput = out
        process.standardError = out
        guard (try? process.run()) != nil else { return nil }
        let printed = out.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: printed, as: UTF8.self)
    }

    private func lines(_ text: String) -> String {
        text.replacingOccurrences(of: "\\n", with: "\n").replacingOccurrences(of: "\\t", with: "\t")
    }
}
