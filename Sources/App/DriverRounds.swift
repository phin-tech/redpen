import AppKit

/// The driver's steps for Rounds (`Rounds.swift`). Open Local Changes first (`local <folder>`), add notes with `note`
/// and promote them with `select-note` and `act promote`; `run-command changes.review` opens the sheet as ⌘Return does.
///
/// - `round-write <comment|changes|good> <summary…>`: what the sheet's switch and field say.
/// - `round-copy`, `round-send`: its Copy as Prompt and Send Round. `round-close`: closes it.
/// - `round-poll <folder>`: runs Red Pen's own `redpen poll <folder> --timeout 1` on the drive's copy of the data, as
///   the agent writing the branch would, and keeps what it printed. `REDPEN_BINARY` names it, else the one
///   the build makes.
/// - `expect-round-said <words>` (the sheet's line), `expect-round-text <words>` (the round as the agent reads it),
///   `expect-round-polled <words|nothing>` (what the last `round-poll` printed; `nothing` for no round).
extension Driver.Probe {
    func roundStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let round = model.rounds
        switch word {
        case "round-write":
            let words = rest.split(separator: " ", maxSplits: 1).map(String.init)
            let verdicts: [String: ReviewVerdict] = ["comment": .comment, "changes": .requestChanges, "good": .approve]
            guard let first = words.first, let verdict = verdicts[first] else {
                return fail("round-write <comment|changes|good> <summary>")
            }
            round.verdict = verdict
            round.summary = words.count > 1 ? words[1] : ""
            try? await Task.sleep(for: .seconds(0.5))
        case "round-copy":
            await model.copyRound(summary: round.summary, verdict: round.verdict)
        case "round-send":
            await model.sendRound(summary: round.summary, verdict: round.verdict)
            try? await Task.sleep(for: .seconds(0.5))
        case "round-close":
            round.composing = false
            try? await Task.sleep(for: .seconds(1))
        case "round-poll":
            guard let data = ProcessInfo.processInfo.environment["REDPEN_DATA"] else {
                // Without it the binary would read Red Pen's own data.
                return fail("no REDPEN_DATA: the drive has no copy to poll")
            }
            let binary = ProcessInfo.processInfo.environment["REDPEN_BINARY"]
                ?? URL(filePath: FileManager.default.currentDirectoryPath)
                    .appending(path: "ffi/target/release/redpen").standardized.path
            guard FileManager.default.isExecutableFile(atPath: binary) else { return fail("no redpen at \(binary)") }
            let process = Process()
            process.executableURL = URL(filePath: binary)
            process.arguments = ["poll", rest, "--timeout", "1"]
            var environment = ProcessInfo.processInfo.environment
            environment["REDPEN_SETTINGS"] = "\(data)/settings.toml"
            process.environment = environment
            let out = Pipe()
            process.standardOutput = out
            process.standardError = out
            do {
                try process.run()
            } catch {
                return fail("couldn't run \(binary): \(error)")
            }
            let printed = await Task.detached { out.fileHandleForReading.readDataToEndOfFile() }.value
            process.waitUntilExit()
            polled = String(decoding: printed, as: UTF8.self)
            say("redpen poll exited \(process.terminationStatus): \(polled.prefix(160))")
        case "expect-round-said":
            let said = round.said ?? "nothing"
            check(said.contains(rest), "said \(said), expected \(rest)")
        case "expect-round-text":
            switch await model.roundDraft(summary: round.summary, verdict: round.verdict) {
            case .success(let draft):
                check(draft.text.contains(roundText(rest)), "the round says “\(draft.text)”, expected \(rest)")
            case .failure(let error): check(rest == "refused", "no round: \(said(error))")
            case nil: check(false, "no Local Changes to send a round on")
            }
        case "expect-round-polled":
            let wanted = rest == "nothing" ? "No round was sent" : roundText(rest)
            check(polled.contains(wanted), "polled “\(polled)”, expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }
}

/// What the last `round-poll` printed.
@MainActor private var polled = ""

/// A step's words with `\n` as a new line.
private func roundText(_ text: String) -> String { text.replacingOccurrences(of: "\\n", with: "\n") }
