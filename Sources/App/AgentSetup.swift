import AppKit
import Observation
import SwiftUI

/// What Settings › Agent and Settings › Apps show and change: the agent's model and effort as it offers them, an ACP
/// agent of your own, your MCP servers, the specialists, and the other apps whose tools the agent may use. Each change
/// is kept in the settings file at once, for the agent's next conversation.
@MainActor @Observable
final class AgentSetupModel {
    var setup: AgentSetup?
    /// What each agent offers to choose, once it's said, or why it couldn't.
    var offers: [AgentChoice: Result<[OfferedSetting], SetupError>] = [:]
    /// What the last paste of MCP servers did, and whether it worked.
    var pasted: (worked: Bool, said: String)?
    /// Why the last ACP command couldn't be kept.
    var refused: String?
    /// Something changed what the agent's called, for the panel to say.
    var onChange: () -> Void = {}

    private let engine: Engine?

    init(engine: Engine?) {
        self.engine = engine
    }

    func load() async {
        guard let engine else { return }
        setup = await engine.agentSetup()
    }

    /// Asks `agent` what it offers, unless it's said already. A driven run asks only Claude Code, whose list is known:
    /// the others are started to say, so they're stood in for.
    func ask(_ agent: AgentChoice) async {
        guard let engine, offers[agent] == nil else { return }
        if Driver.isDriving && agent != .claude {
            offers[agent] = .success(Self.standInOffers)
            return
        }
        do {
            offers[agent] = .success(try await engine.agentOffers(agent))
        } catch {
            offers[agent] = .failure(SetupError(describe(error)))
        }
    }

    func chosen(for agent: AgentChoice) async -> ChosenModel {
        guard let engine else { return ChosenModel(model: nil, effort: nil) }
        return await engine.chosen(for: agent)
    }

    func choose(_ chosen: ChosenModel, for agent: AgentChoice) async {
        await change { try await $0.choose(chosen, for: agent) }
    }

    func setAcpCommand(_ line: String) async {
        guard let engine else { return }
        do {
            _ = try await engine.setAcp(line)
            refused = nil
            offers[.acp] = nil
            await load()
            onChange()
        } catch {
            refused = describe(error)
        }
    }

    /// Adds the MCP servers the JSON on the pasteboard declares, as Settings' Paste button does.
    func pasteServers(_ json: String) async {
        guard let engine else { return }
        do {
            let names = try await engine.pasteServers(json)
            pasted = (true, "Added \(names.joined(separator: ", ")).")
            await load()
        } catch {
            pasted = (false, describe(error))
        }
    }

    func removeServer(_ name: String) async {
        pasted = nil
        await change { try await $0.removeServer(name) }
    }

    func allow(_ app: String, _ allowed: Bool) async {
        await change { try await $0.allowApp(app, allowed) }
    }

    /// The apps found that you haven't said about yet, which the Agent panel asks about.
    var undecided: [FoundApp] { setup?.apps.filter { $0.allowed == nil } ?? [] }

    private func change(_ edit: (Engine) async throws -> Void) async {
        guard let engine else { return }
        do {
            try await edit(engine)
        } catch {
            pasted = (false, describe(error))
        }
        await load()
        onChange()
    }

    /// What a driven run is offered by an agent other than Claude Code.
    static let standInOffers = [
        OfferedSetting(id: "model", name: "Model", kind: .model, choices: [
            OfferedChoice(value: "anthropic/claude-sonnet", name: "Claude Sonnet", provider: "anthropic"),
            OfferedChoice(value: "openai/gpt-5", name: "GPT-5", provider: "openai"),
        ]),
        OfferedSetting(id: "thinking", name: "Thinking", kind: .effort, choices: [
            OfferedChoice(value: "low", name: "Low", provider: nil),
            OfferedChoice(value: "high", name: "High", provider: nil),
        ]),
    ]
}

struct SetupError: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

extension Engine {
    @concurrent func agentSetup() async -> AgentSetup { core.agentSetup() }
    @concurrent func agentOffers(_ agent: AgentChoice) async throws -> [OfferedSetting] {
        try core.agentOffers(agent: agent)
    }
    @concurrent func chosen(for agent: AgentChoice) async -> ChosenModel { core.chosenFor(agent: agent) }
    @concurrent func choose(_ chosen: ChosenModel, for agent: AgentChoice) async throws {
        try core.chooseModel(agent: agent, chosen: chosen)
    }
    @concurrent func setAcp(_ line: String) async throws -> String { try core.setAcpCommand(line: line) }
    @concurrent func pasteServers(_ json: String) async throws -> [String] { try core.pasteMcpServers(json: json) }
    @concurrent func removeServer(_ name: String) async throws { try core.removeMcpServer(name: name) }
    @concurrent func allowApp(_ id: String, _ allowed: Bool) async throws { try core.allowApp(id: id, allowed: allowed) }
}

/// A model or an effort the agent offers, as a pop-up: the agent's own first, then each it offers.
struct OfferedPicker: View {
    let setting: OfferedSetting
    let value: String?
    let choose: (String?) -> Void

    var body: some View {
        Picker(setting.name, selection: Binding(get: { value ?? "" }, set: { choose($0.isEmpty ? nil : $0) })) {
            Text("Its Own").tag("")
            ForEach(setting.choices, id: \.value) { choice in
                Text(choice.provider.map { "\(choice.name) (\($0))" } ?? choice.name).tag(choice.value)
            }
            // A value kept that the agent no longer offers is still shown, so the pop-up says what's chosen.
            if let value, !value.isEmpty, !setting.choices.contains(where: { $0.value == value }) {
                Text(value).tag(value)
            }
        }
    }
}

/// Settings › Agent: which agent, its model and effort, an ACP agent of your own, your MCP servers and the specialists.
struct AgentSettingsPane: View {
    @Bindable var preferences: Preferences
    let setup: AgentSetupModel
    @State private var command = ""
    @State private var chosen = ChosenModel(model: nil, effort: nil)

    private var agent: AgentChoice { preferences.settings?.agent ?? .claude }

    var body: some View {
        Form {
            Section {
                Picker("Agent", selection: Binding(
                    get: { agent },
                    set: { picked in preferences.change { $0.agent = picked } }
                )) {
                    ForEach(preferences.agents, id: \.choice) { option in
                        Text(label(option)).tag(option.choice).selectionDisabled(!option.ready)
                    }
                }
                offered
            } header: {
                Text("Agent")
            } footer: {
                Text("Your own coding agent, signed in as you already are. It’s given Red Pen’s tools and your MCP servers "
                    + "below, and started fresh for the next conversation with what’s chosen here.")
                    .foregroundStyle(.secondary)
            }
            Section {
                TextField("ACP command", text: $command, prompt: Text("gemini --acp"))
                    .onSubmit { Task { await setup.setAcpCommand(command) } }
                if let refused = setup.refused {
                    Label(refused, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                }
            } header: {
                Text("ACP Agent")
            } footer: {
                Text("An agent of your own that speaks ACP, by its command line: a name on your PATH or a path from / or ~. "
                    + "Return keeps it, and makes it the agent.")
                    .foregroundStyle(.secondary)
            }
            Section {
                let servers = setup.setup?.servers ?? []
                if servers.isEmpty {
                    Text("None yet.").foregroundStyle(.secondary)
                }
                ForEach(servers, id: \.name) { server in
                    HStack {
                        VStack(alignment: .leading) {
                            Text(server.name)
                            Text(server.line).font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1)
                        }
                        Spacer()
                        Button("Remove") { Task { await setup.removeServer(server.name) } }
                    }
                }
                if let pasted = setup.pasted {
                    Label(pasted.said, systemImage: pasted.worked ? "checkmark.circle" : "exclamationmark.triangle")
                        .foregroundStyle(pasted.worked ? Color.secondary : .red)
                }
            } header: {
                Text("MCP Servers")
            } footer: {
                HStack(alignment: .firstTextBaseline) {
                    Text("Tools of your own beside Red Pen’s. Copy their JSON, as it’s written for Claude Desktop or Cursor, "
                        + "and paste it here.")
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Paste Servers") {
                        let json = NSPasteboard.general.string(forType: .string) ?? ""
                        Task { await setup.pasteServers(json) }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
        .task(id: agent) {
            await setup.load()
            chosen = await setup.chosen(for: agent)
            await setup.ask(agent)
        }
        .onAppear { command = setup.setup?.acpCommand ?? "" }
        .onChange(of: setup.setup?.acpCommand) { _, kept in command = kept ?? "" }
    }

    private func label(_ option: AgentOption) -> String {
        if option.choice == .acp, let setup = setup.setup, setup.agent == .acp { return "ACP: \(setup.agentLabel)" }
        return option.ready ? option.label : "\(option.label) (give its command below first)"
    }

    @ViewBuilder private var offered: some View {
        switch setup.offers[agent] {
        case nil:
            LabeledContent("Model and effort") {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Asking the agent…").foregroundStyle(.secondary)
                }
            }
        case .failure(let why)?:
            LabeledContent("Model and effort") {
                Text("Can’t be chosen: \(why.description)").foregroundStyle(.secondary)
            }
        case .success(let settings)?:
            ForEach(settings, id: \.id) { setting in
                OfferedPicker(setting: setting, value: setting.kind == .model ? chosen.model : chosen.effort) { value in
                    if setting.kind == .model { chosen.model = value } else { chosen.effort = value }
                    let kept = chosen
                    Task { await setup.choose(kept, for: agent) }
                }
            }
        }
    }
}

/// The specialists a review by several asks, or what's wrong with them in the settings file.
private struct SpecialistsSection: View {
    let plan: SpecialistsPlan?
    @State private var open = false

    var body: some View {
        let specialists = plan?.specialists ?? []
        Section {
            if let plan, !plan.problems.isEmpty {
                ForEach(plan.problems, id: \.self) { problem in
                    Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                }
            }
            if !specialists.isEmpty {
                // Folded, since they're read more than changed and the pane would be taller than a laptop's screen.
                DisclosureGroup(isExpanded: $open) {
                    ForEach(specialists, id: \.name) { one in
                        HStack(alignment: .firstTextBaseline) {
                            Image(systemName: one.on ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(one.on ? Color.accentColor : .secondary)
                            Text(one.name).fontWeight(.medium)
                            if one.own { Text("yours").font(.caption).foregroundStyle(.secondary) }
                            Text(one.looksFor).foregroundStyle(.secondary).lineLimit(1)
                            Spacer()
                            Text(one.askedBy).font(.callout.monospaced()).foregroundStyle(.secondary)
                        }
                        .help(one.looksFor)
                    }
                } label: {
                    let asked = specialists.filter(\.on).count
                    Text("\(specialists.count) specialists, \(asked) asked in every review")
                }
            }
        } header: {
            Text("Specialists")
        } footer: {
            Text("Review It with Specialists (Ask menu) asks them at once, \(plan?.atOnce ?? 3) at a time, each in a copy "
                + "of the data. Change them with [specialists] and [[specialist]] in the settings file.")
                .foregroundStyle(.secondary)
        }
    }
}

/// Settings › Apps: your other apps on this Mac that offer the agent their tools, each switched on or off.
struct AppsSettingsPane: View {
    let setup: AgentSetupModel

    var body: some View {
        Form {
            Section {
                let apps = setup.setup?.apps ?? []
                if apps.isEmpty {
                    Text("None found. Corkboard and Microfiche say they’re here as they start.")
                        .foregroundStyle(.secondary)
                }
                ForEach(apps, id: \.id) { app in
                    Toggle(isOn: Binding(
                        get: { app.allowed == true },
                        set: { allowed in Task { await setup.allow(app.id, allowed) } }
                    )) {
                        VStack(alignment: .leading) {
                            Text(app.title)
                            if app.allowed == nil {
                                Text("Not answered yet").font(.callout).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            } header: {
                Text("Your Other Apps")
            } footer: {
                Text("Switch one on and the agent can use its tools from its next conversation.")
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
        .task { await setup.load() }
    }
}

/// At the top of the Agent panel: the apps found that you haven't said about, each asked once until you answer.
struct FoundAppsBanner: View {
    let setup: AgentSetupModel
    let agentName: String
    @State private var notNow: Set<String> = []

    var body: some View {
        let asking = setup.undecided.filter { !notNow.contains($0.id) }
        if let app = asking.first {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "puzzlepiece.extension.fill")
                        .foregroundStyle(.tint)
                    Text("\(app.title) is on this Mac. Let \(agentName) use its tools?")
                        .font(.callout)
                }
                HStack(spacing: 6) {
                    Button("Allow") { Task { await setup.allow(app.id, true) } }
                        .buttonStyle(.borderedProminent)
                    Button("Not Now") { notNow.insert(app.id) }
                    Button("Never") { Task { await setup.allow(app.id, false) } }
                }
                .controlSize(.small)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.accentColor.opacity(0.08))
            .overlay(alignment: .bottom) { Divider() }
        }
    }
}

/// Settings › Profiles: unified view for named agent profiles, assignments (Explain & slash commands), and review
/// specialists.
struct ProfilesSettingsPane: View {
    let preferences: Preferences
    let setup: AgentSetupModel
    let prompts: [AgentPrompt]

    var body: some View {
        Form {
            AgentProfilesSection(preferences: preferences, setup: setup, prompts: prompts)
            SpecialistsSection(plan: setup.setup?.specialists)
        }
        .formStyle(.grouped)
        .frame(width: 540, height: 460)
        .task { await setup.load() }
    }
}

/// Settings › Profiles content: named profiles (agent + model + effort) and which profile Explain and slash commands use.
private struct AgentProfilesSection: View {
    let preferences: Preferences
    let setup: AgentSetupModel
    let prompts: [AgentPrompt]
    @State private var editing: NativeState.AgentProfile?
    @State private var adding = false
    @State private var assignmentsOpen = false

    private var state: NativeState { NativeState.shared }

    var body: some View {
        let profiles = state.stored.agentProfiles
        Section {
            if profiles.isEmpty {
                Text("None yet. Add a profile (for example, a fast model for Explain) to assign it below.")
                    .foregroundStyle(.secondary)
            }
            ForEach(profiles) { profile in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(profile.name).fontWeight(.medium)
                            if profile.inSpecialistReview {
                                Text("Specialist")
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(RedPenTheme.vermilionTint, in: Capsule())
                                    .foregroundStyle(RedPenTheme.vermilion)
                            }
                        }
                        Text(profile.summary).font(.callout).foregroundStyle(.secondary)
                        if let instructions = profile.instructions, !instructions.isEmpty {
                            Text(instructions)
                                .font(.caption)
                                .foregroundStyle(.tertiary)
                                .lineLimit(1)
                        }
                    }
                    Spacer()
                    Button("Edit…") { editing = profile }
                    Button("Remove") { state.removeProfile(id: profile.id) }
                }
            }
            if !profiles.isEmpty {
                profilePicker(title: "Explain (selected text)", taskKey: "explain", profiles: profiles)
                if !prompts.isEmpty {
                    DisclosureGroup(isExpanded: $assignmentsOpen) {
                        ForEach(prompts, id: \.command) { prompt in
                            profilePicker(
                                title: "\(prompt.name) (/\(prompt.slash))",
                                taskKey: prompt.command,
                                profiles: profiles
                            )
                        }
                    } label: {
                        let assigned = prompts.filter { state.profile(for: $0.command) != nil }.count
                        Text("Slash commands (\(assigned) custom)")
                    }
                }
            }
        } header: {
            Text("Profiles")
        } footer: {
            HStack(alignment: .firstTextBaseline) {
                Text("Assign a profile to Explain or any slash command. Anything left on Default uses the main agent above.")
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Add Profile…") { adding = true }
            }
        }
        .sheet(isPresented: $adding) {
            EditProfileSheet(
                preferences: preferences,
                setup: setup,
                initial: nil
            ) { saved in
                state.upsertProfile(saved)
            }
        }
        .sheet(item: $editing) { profile in
            EditProfileSheet(
                preferences: preferences,
                setup: setup,
                initial: profile
            ) { saved in
                state.upsertProfile(saved)
            }
        }
    }

    private func profilePicker(
        title: String, taskKey: String, profiles: [NativeState.AgentProfile]
    ) -> some View {
        Picker(title, selection: Binding(
            get: { state.stored.profileAssignments[taskKey] ?? "" },
            set: { state.assign(profileId: $0.isEmpty ? nil : $0, to: taskKey) }
        )) {
            Text("Default").tag("")
            ForEach(profiles) { profile in
                Text("\(profile.name) (\(profile.summary))").tag(profile.id)
            }
        }
    }
}

private struct EditProfileSheet: View {
    let preferences: Preferences
    let setup: AgentSetupModel
    let initial: NativeState.AgentProfile?
    let onSave: (NativeState.AgentProfile) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var agent: AgentChoice = .claude
    @State private var model: String?
    @State private var effort: String?
    @State private var instructions = ""
    @State private var inSpecialistReview = false

    var body: some View {
        Form {
            Section {
                TextField("Name", text: $name, prompt: Text("Fast"))
                Picker("Agent", selection: $agent) {
                    ForEach(preferences.agents, id: \.choice) { option in
                        Text(option.label).tag(option.choice).selectionDisabled(!option.ready)
                    }
                }
                switch setup.offers[agent] {
                case nil:
                    LabeledContent("Model and effort") {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("Asking the agent…").foregroundStyle(.secondary)
                        }
                    }
                case .failure(let why)?:
                    LabeledContent("Model and effort") {
                        Text("Can’t be chosen: \(why.description)").foregroundStyle(.secondary)
                    }
                case .success(let settings)?:
                    ForEach(settings, id: \.id) { setting in
                        OfferedPicker(setting: setting, value: setting.kind == .model ? model : effort) { value in
                            if setting.kind == .model { model = value } else { effort = value }
                        }
                    }
                }
            } header: {
                Text(initial == nil ? "New Profile" : "Edit Profile")
            }
            Section {
                TextField("Instructions / lens (optional)", text: $instructions,
                          prompt: Text("e.g. Explain concisely, focusing on control flow and edge cases."),
                          axis: .vertical)
                    .lineLimit(3...6)
                Toggle("Include in Specialist Review", isOn: $inSpecialistReview)
            } footer: {
                Text("Instructions are prepended whenever this profile runs for Explain or a slash command.")
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(width: 440)
        .background(HiddenWhenDriving())
        .fixedSize(horizontal: false, vertical: true)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { dismiss() }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Save") {
                    let trimmed = name.trimmingCharacters(in: .whitespaces)
                    guard !trimmed.isEmpty else { return }
                    let trimmedInstructions = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
                    let saved = NativeState.AgentProfile(
                        id: initial?.id ?? UUID().uuidString,
                        name: trimmed,
                        agentRaw: agent.profileRaw,
                        model: model,
                        effort: effort,
                        instructions: trimmedInstructions.isEmpty ? nil : trimmedInstructions,
                        inSpecialistReview: inSpecialistReview
                    )
                    onSave(saved)
                    dismiss()
                }
                .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .onAppear {
            if let initial {
                name = initial.name
                agent = initial.agentChoice
                model = initial.model
                effort = initial.effort
                instructions = initial.instructions ?? ""
                inSpecialistReview = initial.inSpecialistReview
            } else {
                agent = preferences.settings?.agent ?? .claude
            }
        }
        .task(id: agent) {
            await setup.ask(agent)
        }
    }
}
