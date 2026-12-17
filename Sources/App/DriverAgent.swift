import AppKit
import SwiftUI

/// The driver's steps for the Agent panel. Events go in through the same stream the agent's feed uses, so the panel is
/// checked as it hears a real agent, with none running.
///
/// - `agent-show`: shows the panel. `agent-all <on|off>`: about all pull requests, or the selected one.
/// - `agent-stand-in [short]`: a stand-in where the agent would start, which only remembers what it's sent. Stop ends
///   it, as it does Claude Code, or with `short` stops it short, as a Pi.
/// - `agent-send <text>`: sends as the composer does. `agent-stop`: as ⌘. does.
/// - `agent-say <text>`, `agent-think <text>`, `agent-tool <name> <label>`, `agent-tool-end [failed]` (the last tool
///   still running), `agent-done`, `agent-fail <why>`, `agent-end <why>`: as the agent would say them.
/// - `agent-wait [seconds]`: until the agent's answered, two minutes unless said.
/// - `agent-state`: the conversation shown, on stderr.
/// - `expect-agent <n>` things said, `expect-agent-busy <yes|no>`, `expect-agent-sent <n>` to the stand-in,
///   `expect-agent-said <text>` somewhere in its answers, `expect-agent-draft <text|empty>`,
///   `expect-agent-running <yes|no>` (its agent), `expect-agent-about <owner/repo#n|all>`,
///   `expect-agent-shown <yes|no>`. A new line in a draft is written `\\n`.
extension Driver.Probe {
    func agentStep(_ word: String, _ rest: String) async -> Bool {
        let agent = model.agent
        let topic = model.agentTopic
        let thread = agent.thread(topic)
        switch word {
        case "agent-show":
            // Without animation: a window that's never on screen doesn't run the inspector's, and leaves it no width.
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) { agent.shown = true }
            try? await Task.sleep(for: .seconds(0.5))
        case "agent-all":
            agent.aboutAll = rest != "off"
        case "agent-stand-in":
            agent.useStandIn(stopsShort: rest == "short")
        case "agent-send":
            agent.send(rest, topic: topic)
        case "agent-stop":
            await agent.stop(topic)
        case "expect-agent-running":
            check(thread.running == (rest == "yes"), "running \(thread.running), expected \(rest)")
        case "expect-agent-shown":
            check(agent.shown == (rest == "yes"), "shown \(agent.shown), expected \(rest)")
        case "expect-agent-about":
            check((topic ?? "all") == rest, "about \(topic ?? "all"), expected \(rest)")
        case "agent-say":
            agent.inject(.text(text: rest.replacingOccurrences(of: "\\n", with: "\n")), topic: topic)
        case "agent-think":
            agent.inject(.thought(text: rest), topic: topic)
        case "agent-tool":
            let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
            let id = "tool-\(thread.said.count)"
            agent.inject(.tool(id: id, name: parts.first ?? "", label: parts.count > 1 ? parts[1] : ""), topic: topic)
        case "agent-tool-end":
            let running = thread.said.last { if case .tool(_, _, _, .running) = $0 { true } else { false } }
            guard case .tool(let id, _, _, _) = running else { return fail("no tool running") }
            agent.inject(.toolEnded(id: id, failed: rest == "failed"), topic: topic)
        case "agent-done":
            agent.inject(.done, topic: topic)
        case "agent-fail":
            agent.inject(.failed(why: rest), topic: topic)
        case "agent-end":
            agent.inject(.ended(why: rest), topic: topic)
        case "agent-wait":
            let until = ContinuousClock.now + .seconds(Double(rest) ?? 120)
            // The first answer may not have begun yet.
            try? await Task.sleep(for: .seconds(1))
            while thread.busy && ContinuousClock.now < until { try? await Task.sleep(for: .milliseconds(200)) }
            check(!thread.busy, "the agent answered in time")
        case "agent-state":
            let responder = window?.firstResponder
            let keys = responder.map { String(describing: type(of: $0)) } ?? "nothing"
            let at = (responder as? NSView).map { " at \($0.convert($0.bounds, to: nil))" } ?? ""
            say("agent about \(topic ?? "all"), shown \(agent.shown), busy \(thread.busy), "
                + "waiting \(thread.waiting.count), draft \(thread.draft.debugDescription), "
                + "focus asked \(agent.focusRequests), keys in \(keys)\(at), window \(window?.frame.size ?? .zero)")
            for said in thread.said { say("  \(said)") }
        case "expect-agent":
            check(thread.said.count == Int(rest), "\(thread.said.count) things said, expected \(rest)")
        case "expect-agent-busy":
            check(thread.busy == (rest == "yes"), "busy \(thread.busy), expected \(rest)")
        case "expect-agent-sent":
            check(agent.standInSent.count == Int(rest), "\(agent.standInSent.count) sent, expected \(rest)")
        case "expect-agent-said":
            let found = thread.said.contains {
                if case .agent(let text) = $0 { text.localizedCaseInsensitiveContains(rest) } else { false }
            }
            check(found, "the agent said \(rest.debugDescription)")
        case "expect-agent-draft":
            let draft = thread.draft.isEmpty ? "empty" : thread.draft.replacingOccurrences(of: "\n", with: "\\n")
            check(draft == rest, "draft \(draft.debugDescription), expected \(rest.debugDescription)")
        default:
            return fail("no step \(word)")
        }
        try? await Task.sleep(for: .milliseconds(100))
        return true
    }
}
