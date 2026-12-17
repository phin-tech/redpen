import AppKit
import SwiftUI

/// Settings › Triggers: rules that fire when new (or updated) pull requests match a search query.
struct TriggersSettingsPane: View {
    let model: AppModel
    @State private var editing: TriggerRule?
    @State private var isAdding = false

    private var triggers: TriggerRunner { model.triggers }

    static let exampleTriggers: [TriggerRule] = [
        TriggerRule(
            id: "example-auto-review",
            name: "Auto-Review Direct Requests",
            enabled: false,
            query: "is:direct -is:draft",
            onNewCommits: false,
            action: .review(prompt: "ask.review", profileId: nil, agent: nil, model: nil, effort: nil),
            notify: true
        ),
        TriggerRule(
            id: "example-flag-ready",
            name: "Flag Ready PRs",
            enabled: false,
            query: "is:direct is:return is:team -is:draft",
            onNewCommits: true,
            action: .flag(mark: "review"),
            notify: true
        ),
        TriggerRule(
            id: "example-specialists",
            name: "Specialists Review on Queue",
            enabled: false,
            query: "is:direct is:return is:team -is:draft",
            onNewCommits: false,
            action: .specialists,
            notify: true
        ),
        TriggerRule(
            id: "example-team-script",
            name: "Log Team PRs",
            enabled: false,
            query: "is:team -is:draft",
            onNewCommits: false,
            action: .script(command: "echo \"New PR: $REDPEN_REPO#$REDPEN_NUMBER — $REDPEN_TITLE\""),
            notify: true
        ),
    ]

    var body: some View {
        Form {
            Section {
                if triggers.rules.isEmpty {
                    Text("No triggers yet. Add one to automatically review incoming pull requests or run a script when a PR matches a search.")
                        .foregroundStyle(.secondary)
                        .font(.callout)
                } else {
                    ForEach(triggers.rules, id: \.id) { rule in
                        TriggerRowView(
                            rule: rule,
                            selectedPull: model.pull,
                            onToggle: { enabled in
                                var updated = rule
                                updated.enabled = enabled
                                Task { _ = await triggers.save(updated) }
                            },
                            onEdit: { editing = rule },
                            onRun: {
                                if let pull = model.pull {
                                    triggers.runNow(rule: rule, pull: pull, model: model)
                                }
                            },
                            onDelete: {
                                Task { await triggers.delete(rule.id) }
                            }
                        )
                    }
                }
                HStack {
                    Button("Add Trigger…") { isAdding = true }
                    Menu("Add Example") {
                        ForEach(Self.exampleTriggers, id: \.id) { example in
                            Button(example.name) {
                                Task { await triggers.add(example: example) }
                            }
                        }
                    }
                    .fixedSize()
                    Spacer()
                }
            } header: {
                Text("Triggers")
            } footer: {
                Text("Triggers run after a refresh when a pull request arrives or starts to match: once for each, or with new commits on, once for each commit.")
            }

            if !triggers.runs.isEmpty {
                Section("Recent Runs") {
                    ForEach(triggers.runs.prefix(10)) { run in
                        HStack(alignment: .top, spacing: 8) {
                            statusIcon(run.status)
                                .frame(width: 16)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack {
                                    Text(run.triggerName).fontWeight(.medium)
                                    Text(run.pullTopic)
                                        .font(.caption.monospaced())
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Text(run.startedAt, style: .relative)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    if run.status == .running && run.stoppable {
                                        Button("Stop") { triggers.stopRunning() }
                                            .controlSize(.small)
                                    }
                                }
                                Text(run.summary)
                                    .font(.caption)
                                    .foregroundStyle(run.status == .failed ? .red : .secondary)
                                    .lineLimit(2)
                            }
                        }
                    }
                }
            }

            if !triggers.path.isEmpty {
                Section("Configuration File") {
                    HStack {
                        Text(verbatim: (triggers.path as NSString).abbreviatingWithTildeInPath)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                        Spacer()
                        Button("Reveal in Finder") {
                            let url = URL(filePath: triggers.path)
                            if FileManager.default.fileExists(atPath: triggers.path) {
                                NSWorkspace.shared.activateFileViewerSelecting([url])
                            } else {
                                NSWorkspace.shared.open(url.deletingLastPathComponent())
                            }
                        }
                        .controlSize(.small)
                    }
                }
            }

            if let error = triggers.error {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                }
            }
        }
        .formStyle(.grouped)
        .task {
            await triggers.load()
            if triggers.draftQuery != nil {
                isAdding = true
            }
        }
        .onChange(of: triggers.draftQuery) { _, newValue in
            if newValue != nil {
                isAdding = true
            }
        }
        .sheet(isPresented: $isAdding, onDismiss: {
            triggers.draftName = nil
            triggers.draftQuery = nil
        }) {
            TriggerEditorSheet(
                initial: nil,
                initialName: triggers.draftName ?? "",
                initialQuery: triggers.draftQuery ?? "",
                model: model
            ) { rule in
                Task { _ = await triggers.save(rule) }
            }
        }
        .sheet(item: $editing) { rule in
            TriggerEditorSheet(initial: rule, initialName: rule.name, initialQuery: rule.query, model: model) { updated in
                Task { _ = await triggers.save(updated) }
            }
        }
    }

    @ViewBuilder
    private func statusIcon(_ status: TriggerRunLog.Status) -> some View {
        switch status {
        case .running:
            ProgressView().controlSize(.small)
        case .succeeded:
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
        case .failed:
            Image(systemName: "xmark.circle.fill").foregroundStyle(.red)
        }
    }
}

extension TriggerRule: Identifiable {}

private struct TriggerRowView: View {
    let rule: TriggerRule
    let selectedPull: PullRow?
    let onToggle: (Bool) -> Void
    let onEdit: () -> Void
    let onRun: () -> Void
    let onDelete: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Toggle("", isOn: Binding(get: { rule.enabled }, set: onToggle))
                .labelsHidden()
                .toggleStyle(.switch)
                .controlSize(.small)
                .padding(.top, 2)

            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(rule.name).fontWeight(.medium)
                    if rule.onNewCommits {
                        badge("New commits")
                    }
                    if rule.notify {
                        badge("Notify")
                    }
                }
                Text(rule.query)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Text(actionSummary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            Spacer()

            HStack(spacing: 4) {
                if let pull = selectedPull {
                    Button {
                        onRun()
                    } label: {
                        Image(systemName: "play.fill")
                    }
                    .buttonStyle(.borderless)
                    .help("Run on \(pull.repo)#\(pull.number)")
                }
                Button("Edit") { onEdit() }
                    .controlSize(.small)
                Button(role: .destructive) {
                    onDelete()
                } label: {
                    Image(systemName: "trash")
                }
                .buttonStyle(.borderless)
                .help("Delete Trigger")
            }
        }
        .padding(.vertical, 2)
    }

    private func badge(_ text: String) -> some View {
        Text(text)
            .font(.caption2)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(.quaternary, in: Capsule())
    }

    private var actionSummary: String {
        switch rule.action {
        case .review(let prompt, let profileId, let agent, let model, _):
            let profileName: String
            if let profileId,
               let profile = NativeState.shared.stored.agentProfiles.first(where: { $0.id == profileId }) {
                profileName = profile.name
            } else if let agent {
                profileName = model.map { "\(agent) (\($0))" } ?? "\(agent)"
            } else {
                profileName = "Default Agent"
            }
            return "Review (\(prompt)) · \(profileName)"
        case .specialists:
            return "Review with Specialists"
        case .script(let command):
            return "Script: \(command)"
        case .flag(let mark):
            return "Flag for Review (mark: \(mark))"
        }
    }
}

/// Sheet for creating or editing a trigger rule.
private struct TriggerEditorSheet: View {
    enum ActionKind: String, CaseIterable {
        case review = "Review with Agent"
        case specialists = "Review with Specialists"
        case flag = "Flag for Review"
        case script = "Run Script"
    }

    let initial: TriggerRule?
    let model: AppModel
    let onSave: (TriggerRule) -> Void

    @Environment(\.dismiss) private var dismiss

    @State private var name: String
    @State private var query: String
    @State private var onNewCommits: Bool
    @State private var notify: Bool
    @State private var actionKind: ActionKind
    @State private var promptChoice: String
    @State private var customPrompt: String
    @State private var profileChoice: String // "" = default, profile.id, or "__custom__"
    @State private var customAgent: AgentChoice
    @State private var customModel: String
    @State private var customEffort: String
    @State private var scriptCommand: String
    @State private var flagMark: String
    @State private var previewCount: UInt32?

    init(
        initial: TriggerRule?,
        initialName: String = "",
        initialQuery: String,
        model: AppModel,
        onSave: @escaping (TriggerRule) -> Void
    ) {
        self.initial = initial
        self.model = model
        self.onSave = onSave

        _name = State(initialValue: initial?.name ?? initialName)
        _query = State(initialValue: initial?.query ?? initialQuery)
        _onNewCommits = State(initialValue: initial?.onNewCommits ?? false)
        _notify = State(initialValue: initial?.notify ?? true)

        switch initial?.action {
        case .specialists:
            _actionKind = State(initialValue: .specialists)
            _promptChoice = State(initialValue: "ask.review")
            _customPrompt = State(initialValue: "")
            _profileChoice = State(initialValue: "")
            _customAgent = State(initialValue: .claude)
            _customModel = State(initialValue: "")
            _customEffort = State(initialValue: "")
            _scriptCommand = State(initialValue: "")
            _flagMark = State(initialValue: "review")
        case .script(let command):
            _actionKind = State(initialValue: .script)
            _promptChoice = State(initialValue: "ask.review")
            _customPrompt = State(initialValue: "")
            _profileChoice = State(initialValue: "")
            _customAgent = State(initialValue: .claude)
            _customModel = State(initialValue: "")
            _customEffort = State(initialValue: "")
            _scriptCommand = State(initialValue: command)
            _flagMark = State(initialValue: "review")
        case .flag(let mark):
            _actionKind = State(initialValue: .flag)
            _promptChoice = State(initialValue: "ask.review")
            _customPrompt = State(initialValue: "")
            _profileChoice = State(initialValue: "")
            _customAgent = State(initialValue: .claude)
            _customModel = State(initialValue: "")
            _customEffort = State(initialValue: "")
            _scriptCommand = State(initialValue: "")
            _flagMark = State(initialValue: mark)
        case .review(let prompt, let profileId, let agent, let modelName, let effort):
            _actionKind = State(initialValue: .review)
            let isKnown = model.agent.prompts.contains { $0.command == prompt }
            _promptChoice = State(initialValue: isKnown ? prompt : "__custom__")
            _customPrompt = State(initialValue: isKnown ? "" : prompt)
            if let profileId {
                _profileChoice = State(initialValue: profileId)
            } else if agent != nil || modelName != nil || effort != nil {
                _profileChoice = State(initialValue: "__custom__")
            } else {
                _profileChoice = State(initialValue: "")
            }
            _customAgent = State(initialValue: agent ?? .claude)
            _customModel = State(initialValue: modelName ?? "")
            _customEffort = State(initialValue: effort ?? "")
            _scriptCommand = State(initialValue: "")
            _flagMark = State(initialValue: "review")
        case nil:
            _actionKind = State(initialValue: .review)
            _promptChoice = State(initialValue: "ask.review")
            _customPrompt = State(initialValue: "")
            _profileChoice = State(initialValue: "")
            _customAgent = State(initialValue: .claude)
            _customModel = State(initialValue: "")
            _customEffort = State(initialValue: "")
            _scriptCommand = State(initialValue: "")
            _flagMark = State(initialValue: "review")
        }
    }

    private var pullPrompts: [AgentPrompt] {
        model.agent.prompts.filter { $0.scope == .pull }
    }

    private var canSave: Bool {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        if actionKind == .script {
            return !scriptCommand.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        if actionKind == .flag {
            return readMark(typed: flagMark) != nil
        }
        if actionKind == .review && promptChoice == "__custom__" {
            return !customPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        return true
    }

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section("When") {
                    TextField("Name", text: $name, prompt: Text("e.g. Auto-review API PRs"))
                    if !model.lists.searches.isEmpty {
                        HStack {
                            Text("Saved Search")
                            Spacer()
                            Menu("Fill from Saved Search…") {
                                ForEach(model.lists.searches, id: \.name) { search in
                                    Button("\(search.name) (\(search.query))") {
                                        query = search.query
                                        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                            name = search.name
                                        }
                                    }
                                }
                            }
                            .menuStyle(.borderlessButton)
                            .fixedSize()
                        }
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        TextField("Search condition", text: $query, prompt: Text("repo:acme/api -is:draft"))
                            .font(.body.monospaced())
                        if let count = previewCount {
                            Text("Matches \(count) current pull request\(count == 1 ? "" : "s")")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    Toggle("Also run on new commits or when ready for review", isOn: $onNewCommits)
                }

                Section("Action") {
                    Picker("Do", selection: $actionKind) {
                        ForEach(ActionKind.allCases, id: \.self) { kind in
                            Text(kind.rawValue).tag(kind)
                        }
                    }

                    switch actionKind {
                    case .review:
                        Picker("Prompt", selection: $promptChoice) {
                            ForEach(pullPrompts, id: \.command) { prompt in
                                Text(prompt.name).tag(prompt.command)
                            }
                            Divider()
                            Text("Custom Prompt…").tag("__custom__")
                        }
                        if promptChoice == "__custom__" {
                            TextField("Prompt text", text: $customPrompt, prompt: Text("Focus on security and error handling…"), axis: .vertical)
                                .lineLimit(2...4)
                        }

                        Picker("Profile", selection: $profileChoice) {
                            Text("Default Agent Settings").tag("")
                            let profiles = NativeState.shared.stored.agentProfiles
                            if !profiles.isEmpty {
                                Divider()
                                ForEach(profiles) { profile in
                                    Text(profile.name).tag(profile.id)
                                }
                            }
                            Divider()
                            Text("Custom Override…").tag("__custom__")
                        }

                        if profileChoice == "__custom__" {
                            Picker("Agent", selection: $customAgent) {
                                Text("Claude").tag(AgentChoice.claude)
                                Text("Pi").tag(AgentChoice.pi)
                                Text("Omp").tag(AgentChoice.omp)
                                Text("Pig").tag(AgentChoice.pig)
                                Text("ACP").tag(AgentChoice.acp)
                            }
                            TextField("Model (optional)", text: $customModel, prompt: Text("e.g. sonnet"))
                            TextField("Effort (optional)", text: $customEffort, prompt: Text("e.g. high"))
                        }

                    case .specialists:
                        Text("Runs all configured specialists on the pull request and adds their notes to the diff.")
                            .font(.caption)
                            .foregroundStyle(.secondary)

                    case .flag:
                        TextField("Mark label", text: $flagMark, prompt: Text("review"))
                        Text("Adds this mark chip directly to matching pull requests in the main window (filterable with mark:\(readMark(typed: flagMark) ?? "review")).")
                            .font(.caption)
                            .foregroundStyle(.secondary)

                    case .script:
                        TextField("Shell command", text: $scriptCommand, prompt: Text("e.g. ~/bin/prep-review.sh"), axis: .vertical)
                            .font(.body.monospaced())
                            .lineLimit(2...4)
                        Text("Runs in your login shell with REDPEN_REPO, REDPEN_NUMBER, REDPEN_TITLE, REDPEN_AUTHOR, REDPEN_URL, REDPEN_HEAD_SHA and JSON on stdin.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                Section {
                    Toggle("Notify me when finished", isOn: $notify)
                }
            }
            .formStyle(.grouped)

            Divider()
            HStack {
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button(initial == nil ? "Add Trigger" : "Save") {
                    save()
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!canSave)
            }
            .padding()
        }
        .frame(width: 480, height: 470)
        .task(id: query) {
            previewCount = await model.triggers.preview(query)
        }
    }

    private func save() {
        let action: TriggerAction
        switch actionKind {
        case .review:
            let prompt = promptChoice == "__custom__"
                ? customPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
                : promptChoice
            let profileId: String? = (profileChoice.isEmpty || profileChoice == "__custom__") ? nil : profileChoice
            let agent: AgentChoice? = profileChoice == "__custom__" ? customAgent : nil
            let modelName: String? = (profileChoice == "__custom__" && !customModel.trimmingCharacters(in: .whitespaces).isEmpty)
                ? customModel.trimmingCharacters(in: .whitespaces)
                : nil
            let effort: String? = (profileChoice == "__custom__" && !customEffort.trimmingCharacters(in: .whitespaces).isEmpty)
                ? customEffort.trimmingCharacters(in: .whitespaces)
                : nil
            action = .review(
                prompt: prompt,
                profileId: profileId,
                agent: agent,
                model: modelName,
                effort: effort
            )
        case .specialists:
            action = .specialists
        case .flag:
            action = .flag(mark: flagMark.trimmingCharacters(in: .whitespacesAndNewlines))
        case .script:
            action = .script(command: scriptCommand.trimmingCharacters(in: .whitespacesAndNewlines))
        }

        let rule = TriggerRule(
            id: initial?.id ?? UUID().uuidString,
            name: name.trimmingCharacters(in: .whitespacesAndNewlines),
            enabled: initial?.enabled ?? true,
            query: query.trimmingCharacters(in: .whitespacesAndNewlines),
            onNewCommits: onNewCommits,
            action: action,
            notify: notify
        )
        onSave(rule)
    }
}
