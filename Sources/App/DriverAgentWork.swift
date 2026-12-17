import AppKit
import SwiftUI

/// The driver's steps for the agent's other work: Settings › Agent and Apps, a review by specialists, Validate the
/// Comment and the threads under a tour's stops. No agent runs: the specialists and the validator are stand-ins that
/// answer as the real ones' answers are kept, and the agent's reply at a stop is kept as `tour_reply` keeps it.
///
/// - `ai-setup`: reads Settings › Agent and Apps again. `ai-state`: what they show, on stderr.
/// - `ai-apps <id:Title,…>`: made-up apps announced in a folder of their own, found as Corkboard would be.
///   `ai-allow <id> <yes|no>`: as their switch does. `expect-ai-app <id> <yes|no|none>`, `expect-ai-undecided <n>`.
/// - `ai-paste <json>`: as Paste Servers does with that on the pasteboard. `ai-remove-server <name>`.
///   `expect-ai-servers <n>`, `expect-ai-pasted <words>`.
/// - `ai-acp <command line>`: as the ACP command field does. `expect-ai-agent <name>`: the panel's name for it.
/// - `ai-offers`: asks the agent chosen what it offers. `expect-ai-offers <n>`. `ai-choose <model|-> <effort|->`,
///   `expect-ai-chosen <model|-> <effort|->`. `expect-ai-specialists <n>`, `expect-ai-problems <n>`.
/// - `ai-specialists-stand-in`, then `run-command ask.specialists`; `ai-specialists-doing <words>`,
///   `ai-specialists-end <ok|fail> <words>` as the review would say them; `expect-ai-reviewing <yes|no>`,
///   `expect-ai-said <words>` (the specialists' or the validator's last word).
/// - `ai-validate-stand-in [answer]`, then `run-command changes.validate` opens the sheet; `ai-validate-pick <n>` (its
///   `n`th comment), `ai-validate-agent <claude|pi|…>`, `ai-validate-send`; `expect-ai-validate <shown|none>`,
///   `expect-ai-validating <n>`.
/// - `ai-tour <file>`: keeps the tour in that file (as `start_tour` is given one) for the changes shown, and shows it.
///   `ai-tour-stop <n>`, `ai-tour-ask <words>`, `ai-tour-reply <words>` (the agent's, as `tour_reply`),
///   `expect-ai-thread <n>` said at the stop, `expect-ai-waiting <yes|no>`.
/// - `ai-record <words>`: adds a question and `words` as its answer to the pull request's conversation, as
///   `redpen review` does from outside the app.
extension Driver.Probe {
    func agentWorkStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let agent = model.agent
        let setup = agent.setup
        let words = rest.split(separator: " ").map(String.init)
        switch word {
        case "ai-setup":
            await setup.load()
            await model.preferences.load()
        case "ai-state":
            guard let shown = setup.setup else { return fail("no setup read") }
            say("agent \(shown.agent) \(shown.agentLabel), chosen \(shown.chosen), acp \(shown.acpCommand ?? "none")")
            say("servers \(shown.servers.map(\.name)), apps \(shown.apps.map { "\($0.id) \(String(describing: $0.allowed))" })")
            say("specialists \(shown.specialists.specialists.map(\.name)), problems \(shown.specialists.problems)")
        case "ai-apps":
            let folder = FileManager.default.temporaryDirectory.appending(path: "redpen-apps-\(getpid())")
            try? FileManager.default.removeItem(at: folder)
            try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for app in rest.split(separator: ",") {
                let parts = app.split(separator: ":", maxSplits: 1).map(String.init)
                guard parts.count == 2 else { return fail("ai-apps wants id:Title") }
                // A command that's there, so it's taken as still installed.
                let json = #"{"id": "\#(parts[0])", "title": "\#(parts[1])", "command": "/bin/cat", "args": ["mcp"]}"#
                try? json.write(to: folder.appending(path: "\(parts[0]).json"), atomically: true, encoding: .utf8)
            }
            setenv("REDPEN_APPS", folder.path, 1)
            await setup.load()
        case "ai-allow":
            guard words.count == 2 else { return fail("ai-allow wants an id and yes or no") }
            await setup.allow(words[0], words[1] == "yes")
        case "expect-ai-app":
            guard words.count == 2 else { return fail("expect-ai-app wants an id and yes, no or none") }
            let app = setup.setup?.apps.first { $0.id == words[0] }
            let allowed = app.map { $0.allowed.map { $0 ? "yes" : "no" } ?? "none" } ?? "missing"
            check(allowed == words[1], "\(words[0]) is \(allowed), expected \(words[1])")
        case "expect-ai-undecided":
            check(setup.undecided.count == Int(rest), "\(setup.undecided.count) undecided, expected \(rest)")
        case "ai-paste":
            await setup.pasteServers(rest)
        case "ai-remove-server":
            await setup.removeServer(rest)
        case "expect-ai-servers":
            let count = setup.setup?.servers.count ?? 0
            check(count == Int(rest), "\(count) servers, expected \(rest)")
        case "expect-ai-pasted":
            let said = setup.pasted?.said ?? "nothing"
            check(said.contains(rest), "pasting said \(said.debugDescription), expected \(rest.debugDescription)")
        case "ai-acp":
            await setup.setAcpCommand(rest)
            await model.preferences.load()
            try? await Task.sleep(for: .seconds(0.3))
        case "expect-ai-agent":
            check(agent.agentName == rest, "the agent is \(agent.agentName), expected \(rest)")
        case "ai-offers":
            await setup.ask(model.preferences.settings?.agent ?? .claude)
        case "expect-ai-offers":
            let agentChosen = model.preferences.settings?.agent ?? .claude
            let count = (try? setup.offers[agentChosen]?.get())?.count ?? -1
            check(count == Int(rest), "\(count) settings offered, expected \(rest)")
        case "ai-choose":
            guard words.count == 2 else { return fail("ai-choose wants a model and an effort, - for its own") }
            let chosen = ChosenModel(model: words[0] == "-" ? nil : words[0], effort: words[1] == "-" ? nil : words[1])
            await setup.choose(chosen, for: model.preferences.settings?.agent ?? .claude)
        case "expect-ai-chosen":
            let chosen = setup.setup?.chosen
            let got = "\(chosen?.model ?? "-") \(chosen?.effort ?? "-")"
            check(got == rest, "chosen \(got), expected \(rest)")
        case "expect-ai-specialists":
            let count = setup.setup?.specialists.specialists.count ?? 0
            check(count == Int(rest), "\(count) specialists, expected \(rest)")
        case "expect-ai-problems":
            let count = setup.setup?.specialists.problems.count ?? 0
            check(count == Int(rest), "\(count) problems with the specialists, expected \(rest)")
        case "ai-specialists-stand-in":
            agent.specialists.useStandIn()
        case "ai-specialists-doing":
            agent.specialists.hear(.doing(rest))
        case "ai-specialists-end":
            guard let first = words.first else { return fail("ai-specialists-end wants ok or fail") }
            let said = words.dropFirst().joined(separator: " ")
            // What they came to is kept in the pull request's conversation, as the engine keeps it.
            if let topic = agent.specialists.topic, let engine = model.engine {
                try? await engine.record(topic, "Review it with specialists.", said)
            }
            agent.specialists.hear(.finished(said, worked: first == "ok"))
            try? await Task.sleep(for: .seconds(0.5))
        case "expect-ai-reviewing":
            let running = agent.specialists.running ? "yes" : "no"
            check(running == rest, "specialists reviewing \(running), expected \(rest)")
        case "expect-ai-said":
            let said = [agent.specialists.said?.text, agent.validating.said].compactMap(\.self).joined(separator: " | ")
            check(said.contains(rest), "said \(said.debugDescription), expected \(rest.debugDescription)")
        case "ai-validate-stand-in":
            agent.validating.useStandIn()
            if !rest.isEmpty { agent.validating.standInAnswer = rest }
        case "ai-validate-pick":
            guard let changes = model.changes, let at = Int(rest) else { return fail("no changes to validate in") }
            let targets = ValidateModel.targets(in: changes, file: model.reviewing.currentFile)
            guard targets.indices.contains(at - 1) else { return fail("no comment \(rest) to validate") }
            agent.validating.target = targets[at - 1].what
        case "ai-validate-agent":
            guard let choice = AgentChoice(key: rest) else { return fail("no agent \(rest)") }
            agent.validating.agent = choice
            agent.validating.chosen = await setup.chosen(for: choice)
            await setup.ask(choice)
        case "ai-validate-send":
            guard let changes = model.changes else { return fail("no changes") }
            agent.validating.start(in: changes)
            for _ in 0..<40 where !agent.validating.running.isEmpty {
                try? await Task.sleep(for: .milliseconds(100))
            }
            try? await Task.sleep(for: .seconds(0.5))
        case "expect-ai-validate":
            let shown = agent.validating.asking ? "shown" : "none"
            check(shown == rest, "the validate sheet \(shown), expected \(rest)")
        case "expect-ai-validating":
            check(agent.validating.running.count == Int(rest),
                  "\(agent.validating.running.count) validating, expected \(rest)")
        case "ai-tour":
            guard let engine = model.engine, let subject = model.changes?.subject else { return fail("no changes shown") }
            guard let json = try? String(contentsOfFile: rest, encoding: .utf8) else { return fail("can't read \(rest)") }
            do {
                _ = try await engine.keepTour(subject.key, subject.head, by: agent.agentName, json)
            } catch {
                return fail("the tour wasn't kept: \(error)")
            }
            if let pull = model.pull, subject.pull == pull.key {
                await model.loadPullChanges(pull)
            } else if let folder = subject.folder {
                await model.loadChanges(folder)
            }
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) { model.showsTour = true }
            try? await Task.sleep(for: .seconds(0.8))
            check(model.changes?.tour != nil, "a tour shown")
        case "ai-tour-stop":
            guard let stop = UInt32(rest), stop > 0 else { return fail("ai-tour-stop wants a stop from 1") }
            agent.tourThread.selectedStop = stop - 1
            await agent.tourThread.read(model.changes?.tour?.id)
            try? await Task.sleep(for: .seconds(0.5))
        case "ai-tour-ask":
            guard let changes = model.changes, let stop = agent.tourThread.selectedStop else {
                return fail("no stop selected")
            }
            await agent.tourThread.ask(rest, at: stop, changes: changes, agent: agent)
            if let problem = agent.tourThread.problem { return fail(problem) }
        case "ai-tour-reply":
            guard let engine = model.engine, let tour = model.changes?.tour, let stop = agent.tourThread.selectedStop
            else { return fail("no stop selected") }
            try? await engine.sayAtStop(tour.id, stop, by: agent.agentName, rest)
            // The thread is read again on its own every two seconds while an answer's awaited.
            try? await Task.sleep(for: .seconds(2.5))
        case "expect-ai-thread":
            let count = agent.tourThread.selectedStop.map { agent.tourThread.said(at: $0).count } ?? 0
            check(count == Int(rest), "\(count) said at the stop, expected \(rest)")
        case "expect-ai-waiting":
            let waiting = agent.tourThread.waiting.isEmpty ? "no" : "yes"
            check(waiting == rest, "waiting \(waiting), expected \(rest)")
        case "ai-record":
            guard let engine = model.engine, let topic = model.agentTopic else { return fail("no pull request") }
            try? await engine.record(topic, "/review", rest)
            // The panel looks every three seconds while it's open.
            try? await Task.sleep(for: .seconds(3.5))
        default:
            return fail("no step \(word)")
        }
        try? await Task.sleep(for: .milliseconds(100))
        return true
    }
}

extension Engine {
    @concurrent func keepTour(_ subject: String, _ head: String, by: String, _ json: String) async throws -> Int64 {
        try core.keepTour(subject: subject, head: head, by: by, json: json)
    }

    @concurrent func record(_ topic: String?, _ asked: String, _ answered: String) async throws {
        try core.recordInConversation(topic: topic, asked: asked, answered: answered)
    }
}
