import AppKit
import Combine
import SwiftUI
import TypecaseAgentKit

/// The Agent panel: thin wrapper around the shared `TypecaseAgentKit.AgentChatView`, backed by
/// Red Pen's in-process Rust `AgentModel` and `AgentSetupModel`.
struct AgentPanel: View {
    let model: AppModel
    @StateObject private var backend = RedPenAgentBackend()

    private var agent: AgentModel { model.agent }
    private var activeChoice: AgentChoice { model.preferences.settings?.agent ?? .claude }

    var body: some View {
        let topic = model.agentTopic
        let thread = agent.thread(topic)
        let starters = starterPrompts(topic)
        let slashes = allSlashPrompts()

        // Sync snapshot into the ObservableObject backend whenever observable state changes.
        let _ = backend.sync(model: model, topic: topic, thread: thread)

        AgentChatView(
            backend: backend,
            subtitle: topic.map { "Ask about \($0): its changes, its risks, or what to look at first." }
                ?? "Ask about all your pull requests: what to review first, or what’s waiting on you.",
            contextLabel: topic ?? "All Pull Requests",
            contextPrefix: nil,
            placeholder: agent.canStart ? "Ask \(agent.agentName)… (/ for prompts)" : "No agent to ask",
            starterPrompts: starters.map(\.name),
            onStarterPrompt: { name in
                if let prompt = starters.first(where: { $0.name == name }) {
                    agent.ask(prompt, pull: model.pull)
                } else {
                    agent.send(name, topic: topic)
                }
            },
            slashPrompts: slashes.map { AgentSlashPrompt(id: $0.command, name: $0.name, slash: $0.slash) },
            onPickSlashPrompt: { picked in
                if let prompt = slashes.first(where: { $0.command == picked.id }) {
                    choose(prompt)
                }
            },
            draft: Binding(get: { thread.draft }, set: { thread.draft = $0 }),
            focusRequests: agent.focusRequests,
            sendOnReturn: true
        ) {
            HStack(spacing: 6) {
                if model.pull != nil && agent.specialists.canStart {
                    Button { AppCommands.run("ask.specialists", model) } label: {
                        Image(systemName: "person.3")
                            .font(.caption)
                            .foregroundStyle(agent.specialists.topic != nil ? Color.accentColor : .secondary)
                            .frame(width: 22, height: 22)
                            .background(
                                RoundedRectangle(cornerRadius: 5, style: .continuous)
                                    .fill(agent.specialists.topic != nil ? Color.accentColor.opacity(0.14) : .clear)
                            )
                    }
                    .buttonStyle(.plain)
                    .help("Review It with Specialists")
                }
                ScopePillToggle(aboutAll: Binding(get: { agent.aboutAll }, set: { agent.aboutAll = $0 }))
            }
        } banners: {
            FoundAppsBanner(setup: agent.setup, agentName: agent.agentName)
            AgentWorkBanner(model: model)
            if !agent.canStart {
                HStack(alignment: .top, spacing: 7) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .padding(.top, 1)
                    Text("REDPEN_BINARY isn’t set, so no agent can be started. Run the app with scripts/run, which sets it.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.orange.opacity(0.10))
                .overlay(alignment: .bottom) { Divider() }
            }
        }
        .background(Color(nsColor: .textBackgroundColor))
        .onChange(of: thread.revision) { backend.objectWillChange.send() }
        .onChange(of: thread.busy) { backend.objectWillChange.send() }
        .onChange(of: thread.stopping) { backend.objectWillChange.send() }
        .onChange(of: thread.waiting) { backend.objectWillChange.send() }
        .onChange(of: topic) { backend.objectWillChange.send() }
        .task(id: activeChoice) {
            if model.preferences.agents.isEmpty { await model.preferences.load() }
            await agent.setup.load()
            backend.chosen = await agent.setup.chosen(for: activeChoice)
            await agent.setup.ask(activeChoice)
            backend.objectWillChange.send()
        }
        .task(id: topic) {
            // What `redpen review`, the specialists or a validator add to the conversation shows while it's open.
            await agent.setup.load()
            while !Task.isCancelled {
                await agent.readAgainIfChanged(topic)
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }

    private func starterPrompts(_ topic: String?) -> [AgentPrompt] {
        agent.prompts.filter { ($0.scope == .queue) == (topic == nil) }.prefix(4).map { $0 }
    }

    private func allSlashPrompts() -> [AgentPrompt] {
        let specialists = AgentModel.specialistSlashes.map {
            AgentPrompt(command: $0.command, name: $0.name, slash: $0.slash, text: "", scope: .pull)
        }
        return (agent.prompts + specialists).filter { $0.scope == .queue || model.pull != nil }
    }

    private func choose(_ prompt: AgentPrompt) {
        if AgentModel.specialistSlashes.contains(where: { $0.command == prompt.command }) {
            AppCommands.run(prompt.command, model)
            return
        }
        agent.ask(prompt, pull: model.pull)
    }
}

/// Bridges Red Pen's `@Observable` `AppModel`/`AgentModel`/`AgentSetupModel` to `TypecaseAgentKit.AgentChatBackend`.
@MainActor
final class RedPenAgentBackend: ObservableObject, AgentChatBackend {
    private weak var model: AppModel?
    private var topic: String?
    private weak var thread: AgentThread?
    private var queueIDs: [UUID] = []

    var chosen = ChosenModel(model: nil, effort: nil)

    func sync(model: AppModel, topic: String?, thread: AgentThread) {
        self.model = model
        self.topic = topic
        self.thread = thread
        // Keep stable UUIDs for queued prompts so SwiftUI diffing and removal work cleanly.
        while queueIDs.count < thread.waiting.count { queueIDs.append(UUID()) }
        if queueIDs.count > thread.waiting.count { queueIDs.removeLast(queueIDs.count - thread.waiting.count) }
    }

    private var activeChoice: AgentChoice { model?.preferences.settings?.agent ?? .claude }

    var harnesses: [DiscoveredHarness] {
        guard let model else { return [] }
        let options = model.preferences.agents
        if options.isEmpty {
            return [DiscoveredHarness(id: activeChoice.key, label: model.agent.agentName, kind: activeChoice.key, available: model.agent.canStart)]
        }
        return options.map { option in
            DiscoveredHarness(
                id: option.choice.key,
                label: option.label,
                kind: option.choice.key,
                available: option.ready && model.agent.canStart
            )
        }
    }

    var selectedHarnessID: String {
        get { activeChoice.key }
        set {
            guard let model, let choice = AgentChoice(key: newValue) else { return }
            model.preferences.change { $0.agent = choice }
            model.agent.nameAgain()
            objectWillChange.send()
        }
    }

    private var offered: [OfferedSetting] {
        guard let model else { return [] }
        if case .success(let list) = model.agent.setup.offers[activeChoice] { return list }
        return []
    }

    var modelSetting: AgentSetting? {
        guard let setting = offered.first(where: { $0.kind == .model }) else { return nil }
        return convert(setting, current: chosen.model)
    }

    var effortSetting: AgentSetting? {
        guard let setting = offered.first(where: { $0.kind == .effort }) else { return nil }
        return convert(setting, current: chosen.effort)
    }

    var modeSetting: AgentSetting? { nil }

    var isProbingSettings: Bool {
        guard let model else { return false }
        return model.agent.setup.offers[activeChoice] == nil
    }

    var messages: [AgentChatMessage] {
        guard let thread else { return [] }
        return Self.convertTranscript(thread.said, busy: thread.busy)
    }

    var queuedPrompts: [QueuedAgentPrompt] {
        guard let thread else { return [] }
        return zip(queueIDs, thread.waiting).map { id, text in
            QueuedAgentPrompt(id: id, label: text, prompt: text)
        }
    }

    var isAnswering: Bool { thread?.busy ?? false }
    var isSessionStarted: Bool { thread?.running ?? false }
    var statusText: String? { thread?.stopping == true ? "Stopping…" : nil }
    var supportsReset: Bool { false }

    func ensureReady() {
        guard let model else { return }
        Task {
            if model.preferences.agents.isEmpty { await model.preferences.load() }
            await model.agent.setup.load()
            chosen = await model.agent.setup.chosen(for: activeChoice)
            await model.agent.setup.ask(activeChoice)
            objectWillChange.send()
        }
    }

    func choose(setting: AgentSetting, value: String?) {
        guard let model else { return }
        switch setting.kind {
        case .model: chosen.model = value
        case .effort: chosen.effort = value
        default: break
        }
        let next = chosen
        let choice = activeChoice
        objectWillChange.send()
        Task { await model.agent.setup.choose(next, for: choice) }
    }

    func sendPrompt(_ text: String, contextPrefix: String?) {
        guard let model else { return }
        model.agent.send(text, topic: topic)
        objectWillChange.send()
    }

    func stopAnswering() {
        guard let model else { return }
        Task {
            await model.agent.stop(topic)
            objectWillChange.send()
        }
    }

    func removeQueued(_ id: UUID) {
        guard let thread, let idx = queueIDs.firstIndex(of: id), thread.waiting.indices.contains(idx) else { return }
        queueIDs.remove(at: idx)
        thread.waiting.remove(at: idx)
        objectWillChange.send()
    }

    func clearQueue() {
        queueIDs.removeAll()
        thread?.waiting.removeAll()
        objectWillChange.send()
    }

    private func convert(_ setting: OfferedSetting, current: String?) -> AgentSetting {
        let kind: AgentSetting.Kind = switch setting.kind {
        case .model: .model
        case .effort: .effort
        default: .other
        }
        return AgentSetting(
            id: setting.id,
            name: setting.name,
            kind: kind,
            current: current,
            choices: setting.choices.map {
                AgentSetting.Choice(value: $0.value, name: $0.name, description: nil, provider: $0.provider)
            }
        )
    }

    /// Converts Red Pen's flat `[AgentSaid]` stream into `TypecaseAgentKit`'s grouped `[AgentChatMessage]` cards.
    private static func convertTranscript(_ said: [AgentSaid], busy: Bool) -> [AgentChatMessage] {
        var result: [AgentChatMessage] = []
        var pendingTools: [AgentChatMessage.ToolCall] = []
        var pendingThought = ""

        func flushAssistantIfNeeded() {
            guard !pendingTools.isEmpty || !pendingThought.isEmpty else { return }
            result.append(AgentChatMessage(
                id: stableID(index: result.count, tag: "a"),
                role: .assistant,
                text: "",
                thought: pendingThought,
                tools: pendingTools
            ))
            pendingTools = []
            pendingThought = ""
        }

        for (index, item) in said.enumerated() {
            switch item {
            case .you(let text):
                flushAssistantIfNeeded()
                result.append(AgentChatMessage(id: stableID(index: index, tag: "u"), role: .user, text: text))
            case .thought(let text):
                pendingThought += pendingThought.isEmpty ? text : "\n\(text)"
            case .tool(let id, let name, let label, let progress):
                let short = name.split(separator: "__").last.map(String.init) ?? name
                let state: AgentChatMessage.ToolCall.State = switch progress {
                case .running: busy ? .running : .done
                case .done: .done
                case .failed: .failed
                }
                pendingTools.append(AgentChatMessage.ToolCall(
                    id: id.isEmpty ? "t-\(index)" : id,
                    name: short.isEmpty ? name : short,
                    input: label,
                    state: state
                ))
            case .agent(let text):
                result.append(AgentChatMessage(
                    id: stableID(index: index, tag: "m"),
                    role: .assistant,
                    text: text,
                    thought: pendingThought,
                    tools: pendingTools
                ))
                pendingTools = []
                pendingThought = ""
            case .failed(let why):
                flushAssistantIfNeeded()
                result.append(AgentChatMessage(id: stableID(index: index, tag: "e"), role: .error, text: why))
            }
        }
        flushAssistantIfNeeded()
        if busy && result.last?.role != .assistant {
            result.append(AgentChatMessage(id: stableID(index: said.count, tag: "s"), role: .assistant, text: ""))
        }
        return result
    }

    private static func stableID(index: Int, tag: String) -> UUID {
        let byte = tag.utf8.first ?? 0
        let hi = UInt8((index >> 8) & 0xff)
        let lo = UInt8(index & 0xff)
        return UUID(uuid: (0x52, 0x50, 0x41, 0x47, byte, 0, 0, 0, 0, 0, 0, 0, 0, 0, hi, lo))
    }
}

/// Dottie-style pill switcher for This PR vs All Pull Requests.
private struct ScopePillToggle: View {
    @Binding var aboutAll: Bool

    var body: some View {
        HStack(spacing: 2) {
            pill("This", selected: !aboutAll) { aboutAll = false }
            pill("All", selected: aboutAll) { aboutAll = true }
        }
        .padding(2)
        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        .help("Talk about the selected pull request, or all of them (⌥⌘0)")
    }

    private func pill(_ title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button {
            withAnimation(.easeOut(duration: 0.14)) { action() }
        } label: {
            Text(title)
                .font(.caption2.weight(selected ? .semibold : .medium))
                .foregroundStyle(selected ? .white : .secondary)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(selected ? Color.accentColor : Color.clear)
                )
        }
        .buttonStyle(.plain)
    }
}
