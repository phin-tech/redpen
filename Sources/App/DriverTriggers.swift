import AppKit

/// The driver's steps for Triggers: rules kept in the copy, refreshes standing in for a Forge's
/// (`lists2-account-fixture`, `lists2-refresh-account`), harmless echoes for scripts and the Agent panel's stand-in for
/// its agent (`agent-stand-in`), so nothing real is asked or run.
///
/// - `trigger-on`: lets triggers run, as a launch does. They're off in a drive until then.
/// - `trigger-rule <name> | <search> | <flag|script|review> <mark, command or prompt>`: adds one.
/// - `trigger-example <n>`: Add Example's `n`th. `trigger-expect-examples <n>`: the first matches `n` in the lists, and
///   every filter any of them uses is one there is.
/// - `trigger-rename <old> | <new>`: edits one. `trigger-expect-rules <names>`: what there is, joined by commas.
/// - `trigger-run <name>`: Run on the selected pull request. `trigger-stop`: Stop in Recent Runs.
/// - `trigger-silence <seconds>`: how long an agent may say nothing.
/// - `trigger-wait`: until nothing's running, ten seconds at most.
/// - `trigger-expect-run <name> | <words>`: its last run, as `<running|succeeded|failed> <owner/repo#n> <reason>:
///   <summary>`, has the words. `trigger-expect-runs <n>`: how many there have been.
/// - `trigger-expect-notified <words>`: what the last notification would have said.
/// - `trigger-click <address>`: a notification about that pull request, clicked.
/// - `trigger-from-search`: Go › Create Trigger from Search…. `trigger-expect-draft <words|none>`: the search it
///   started from. `trigger-expect-sheet <shown|none>`: the Settings window's sheet.
/// - `trigger-expect-seeded`: starter profiles are added once, and never after you've had your own.
extension Driver.Probe {
    private var settingsSheet: NSWindow? {
        NSApp.windows.first { $0.identifier?.rawValue.contains("Settings") == true && $0 != window }?.attachedSheet
    }

    func triggerStep(_ word: String, _ rest: String) async -> Bool {
        let triggers = model.triggers
        let parts = rest.split(separator: "|").map { $0.trimmingCharacters(in: .whitespaces) }
        func named(_ name: String) -> TriggerRule? { triggers.rules.first { $0.name == name } }
        switch word {
        case "trigger-on":
            await triggers.enable()
        case "trigger-rule":
            let does = parts.last?.split(separator: " ", maxSplits: 1).map(String.init) ?? []
            guard parts.count == 3, does.count == 2 else { return fail("trigger-rule <name> | <search> | <action>") }
            let action: TriggerAction
            switch does[0] {
            case "flag": action = .flag(mark: does[1])
            case "script": action = .script(command: does[1])
            case "review": action = .review(prompt: does[1], profileId: nil, agent: nil, model: nil, effort: nil)
            default: return fail("no action \(does[0])")
            }
            let rule = TriggerRule(
                id: UUID().uuidString, name: parts[0], enabled: true, query: parts[1], onNewCommits: false,
                action: action, notify: true)
            check(await triggers.save(rule), "kept \(parts[0]): \(triggers.error ?? "no error")")
        case "trigger-example":
            guard let n = Int(rest), TriggersSettingsPane.exampleTriggers.indices.contains(n - 1) else {
                return fail("no example \(rest)")
            }
            await triggers.add(example: TriggersSettingsPane.exampleTriggers[n - 1])
        case "trigger-expect-examples":
            let examples = TriggersSettingsPane.exampleTriggers
            let count = await triggers.preview(examples[0].query)
            check(count.map(String.init) == rest, "\(examples[0].name) matches \(count ?? 0), expected \(rest)")
            // One of these is true of any pull request in the Review Queue, so a filter there isn't would show.
            let known = ["is:direct", "is:return", "is:team", "-is:draft"]
            let unknown = examples.flatMap { $0.query.split(separator: " ").map(String.init) }.filter { !known.contains($0) }
            check(unknown.isEmpty, "filters the examples use that aren't known: \(unknown)")
        case "trigger-rename":
            guard parts.count == 2, var rule = named(parts[0]) else { return fail("no trigger to rename in \(rest)") }
            rule.name = parts[1]
            _ = await triggers.save(rule)
        case "trigger-expect-rules":
            let names = triggers.rules.map(\.name).joined(separator: ",")
            check(names == rest, "triggers \(names), expected \(rest)")
        case "trigger-run":
            guard let rule = named(rest), let pull = model.pull else { return fail("nothing to run \(rest) on") }
            triggers.runNow(rule: rule, pull: pull, model: model)
            try? await Task.sleep(for: .milliseconds(300))
        case "trigger-stop":
            triggers.stopRunning()
        case "trigger-silence":
            triggers.silence = .seconds(Double(rest) ?? 1)
        case "trigger-wait":
            try? await Task.sleep(for: .milliseconds(300))
            for _ in 0..<100 where triggers.working { try? await Task.sleep(for: .milliseconds(100)) }
            check(!triggers.working, "the triggers are done")
        case "trigger-expect-run":
            guard parts.count == 2 else { return fail("trigger-expect-run <name> | <words>") }
            let run = triggers.runs.first { $0.triggerName == parts[0] }
            let said = run.map { "\($0.status) \($0.pullTopic) \($0.reason): \($0.summary)" } ?? "none"
            check(said.contains(parts[1]), "\(parts[0])’s run: \(said), expected \(parts[1])")
        case "trigger-expect-runs":
            check(triggers.runs.count == Int(rest), "\(triggers.runs.count) runs, expected \(rest)")
        case "trigger-expect-notified":
            let said = triggers.lastNotification.map { "\($0.title) \($0.body)" } ?? "nothing"
            check(said.contains(rest), "notified \(said), expected \(rest)")
        case "trigger-click":
            guard let link = TriggerNotifications.link(to: rest) else { return fail("no link to \(rest)") }
            Around.open([link])
            try? await Task.sleep(for: .milliseconds(500))
        case "trigger-from-search":
            guard let command = AppCommands.command("lists.create-trigger") else { return fail("no such command") }
            let context = CommandContext(model: model)
            guard command.available(in: context) else { return fail("no search to make a trigger from") }
            command.perform(in: context)
            for _ in 0..<60 where settingsSheet == nil { try? await Task.sleep(for: .milliseconds(50)) }
            try? await Task.sleep(for: .seconds(0.5))
        case "trigger-expect-draft":
            let draft = triggers.draftQuery ?? "none"
            check(draft.contains(rest), "drafting from \(draft), expected \(rest)")
        case "trigger-expect-sheet":
            let shown = settingsSheet == nil ? "none" : "shown"
            check(shown == rest, "Settings’ sheet \(shown), expected \(rest)")
        case "trigger-expect-seeded":
            var stored = NativeState.Stored()
            let first = NativeState.seeded(stored)
            check(first.agentProfiles == NativeState.defaultProfiles, "a first launch has the starter profiles")
            stored.agentProfiles = [NativeState.defaultProfiles[0]]
            stored = NativeState.seeded(stored)
            check(stored.agentProfiles.count == 1, "someone’s own profiles are left as they are")
            stored.agentProfiles = []
            check(NativeState.seeded(stored).agentProfiles.isEmpty, "profiles all deleted stay deleted")
        default:
            return fail("no step \(word)")
        }
        return true
    }
}
