import SwiftUI

/// The changed files under their folders, each with whether it's been Viewed and its counts.
struct FileTree: View {
    @Bindable var model: AppModel

    var body: some View {
        let files = model.changes?.files ?? []
        let viewed = model.changes?.viewed ?? []
        let notedPaths = Set((model.changes?.notes ?? []).filter { !$0.resolved }.map(\.path))
        let folders = Dictionary(grouping: files) { folder(of: $0.path) }
        List(selection: $model.jumpToFile) {
            ForEach(folders.keys.sorted(), id: \.self) { name in
                Section(name.isEmpty ? "Top Level" : name) {
                    ForEach(folders[name] ?? [], id: \.path) { file in
                        FileRow(file: file, viewed: viewed.contains(file.path), hasNotes: notedPaths.contains(file.path)) {
                            Task { await model.toggleViewed(file.path) }
                        }
                        .tag(file.path)
                        .contextMenu {
                            // The Changes menu's commands, on the file clicked rather than the one selected.
                            let context = CommandContext(model: model, file: file.path)
                            ForEach(["changes.viewed", "changes.copy-path"], id: \.self) { id in
                                if let command = AppCommands.command(id) {
                                    CommandItem(command: command, context: context)
                                }
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.inset)
        .scrollContentBackground(.hidden)
        .background(RedPenTheme.chromeBg)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !files.isEmpty {
                // Of the files shown: only what's new may leave out some marked Viewed.
                ViewedCount(viewed: files.filter { viewed.contains($0.path) }.count, of: files.count)
            }
        }
    }
}

struct FileRow: View {
    let file: DiffFile
    let viewed: Bool
    var hasNotes = false
    let toggle: () -> Void

    var body: some View {
        HStack(spacing: 6) {
            Toggle("Viewed", isOn: Binding(get: { viewed }, set: { _ in toggle() }))
                .toggleStyle(.checkbox)
                .labelsHidden()
                .help(viewed ? "Viewed: folded in the diff" : "Mark Viewed")
            Text(URL(filePath: file.path).lastPathComponent)
                .lineLimit(1)
                .truncationMode(.middle)
                .strikethrough(viewed, color: .secondary.opacity(0.6))
                .foregroundStyle(viewed ? .secondary : .primary)
            Spacer(minLength: 4)
            if hasNotes {
                Circle()
                    .fill(RedPenTheme.vermilion)
                    .frame(width: 6, height: 6)
                    .help("Has open review notes")
            }
            if file.added > 0 {
                Text("+\(file.added)").foregroundStyle(RedPenTheme.diffAddText).monospacedDigit()
            }
            if file.removed > 0 {
                Text("−\(file.removed)").foregroundStyle(RedPenTheme.diffDelText).monospacedDigit()
            }
        }
        .font(.callout)
    }
}

struct ViewedCount: View {
    let viewed: Int
    let of: Int

    var body: some View {
        HStack(spacing: 8) {
            ProgressView(value: Double(viewed), total: Double(max(of, 1)))
                .progressViewStyle(.linear)
                .tint(RedPenTheme.vermilion)
                .frame(maxWidth: 72)
            Text("\(viewed) of \(of) viewed")
                .font(.callout)
                .foregroundStyle(.secondary)
                .monospacedDigit()
                .lineLimit(1)
                .fixedSize()
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}

/// The diff of whatever changes are shown, with notes and their actions, and the tour beside it.
struct ChangesPane: View {
    @Bindable var model: AppModel
    let changes: Changes

    var body: some View {
        DiffView(
            changes: changes, jumpToFile: $model.jumpToFile, jumpToLine: $model.jumpToLine,
            composeRequests: model.reviewing.composeRequests, moves: model.diff.moves, move: model.diff.move,
            addNote: { path, line, ink, body in
                Task { await model.addNote(path: path, line: line, ink: ink, body: body) }
            },
            selected: { note, file in
                model.reviewing.selectedNote = note
                model.reviewing.currentFile = file
            },
            act: { action, note in Task { await model.perform(action, on: note) } },
            toggleViewed: { path in Task { await model.toggleViewed(path) } },
            look: model.rowsLook, toggleSince: { Task { await model.toggleSince() } }, notes: model.notesWiring,
            explain: { text, path, lines, pickedProfile in
                let whereText: String = switch (path, lines) {
                case let (p?, r?) where r.lowerBound == r.upperBound: " in `\(p)` (line \(r.lowerBound))"
                case let (p?, r?): " in `\(p)` (lines \(r.lowerBound)–\(r.upperBound))"
                case let (p?, nil): " in `\(p)`"
                default: ""
                }
                let prompt = "Explain this code\(whereText):\n\n```\n\(text)\n```"
                model.inspectorTab = .agent
                model.agent.shown = true
                model.agent.send(
                    prompt, topic: model.agentTopic,
                    profile: pickedProfile ?? NativeState.shared.profile(for: "explain")
                )
            })
        .safeAreaInset(edge: .top, spacing: 0) {
            VStack(spacing: 0) {
                SinceBar(model: model)
                DiffAgentActivityBar(model: model)
            }
        }
        .task { await model.loadNoteStyle() }
        .task(id: HouseAsk(changes)) { await model.showHouseFiles() }
        .sheet(isPresented: Bindable(model.agent.validating).asking) {
            ValidateSheet(model: model, changes: changes, validating: model.agent.validating, setup: model.agent.setup)
        }
        .alert("Couldn’t Do That", isPresented: Binding(
            get: { model.reviewing.problem != nil }, set: { if !$0 { model.reviewing.problem = nil } })
        ) {
            Button("OK") {}
        } message: {
            Text(model.reviewing.problem ?? "")
        }
    }
}

extension AppModel {
    func perform(_ action: NoteAction, on note: DiffNote) async {
        switch action {
        case .resolve: await toggleResolved(note)
        // An Answer isn't part of a review: it's posted to its comment's thread, now, as the GPUI app's p does.
        case .promote where note.answers != nil: await postAnswer(note)
        case .promote: await togglePromoted(note)
        case .reply: noting.open(.reply(note))
        case .edit: noting.open(.edit(note))
        case .propose: await proposeHouse(note)
        case .delete: await delete(note)
        case .ink(let ink): await setInk(note, ink)
        }
    }
}

/// The pull request's part of the window's toolbar. It's declared once, on the window, and each item watches the model
/// itself: SwiftUI builds a toolbar again, and tiles it, each time the view declaring it is drawn again, which in
/// `PullView` was at every selection and switch, and most of what they cost.
struct PullToolbar: ToolbarContent {
    let model: AppModel

    var body: some ToolbarContent {
        ToolbarItem(placement: .principal) { PullShowingPicker(model: model) }
        ToolbarItemGroup {
            PullToolbarItem(model: model) {
                CommandButton(id: "checks.again", model: model, symbol: "arrow.clockwise.circle")
                    .help("Ask the Forge for the checks again")
                CommandButton(id: "pull.open-browser", model: model)
                PullShareLink(model: model)
                UnifiedInspectorToggle(model: model)
            }
        }
        ToolbarItem(placement: .primaryAction) {
            PullToolbarItem(model: model) {
                SubmitReviewToolbarButton(model: model)
            }
        }
    }
}

/// Primary vermilion Review CTA in the toolbar, available on every PR view (Description, Changes, Checks),
/// using native `.borderedProminent` styling so it never bleeds out of macOS's glass toolbar capsule.
private struct SubmitReviewToolbarButton: View {
    let model: AppModel

    var body: some View {
        let enabled = model.pull != nil && model.destination?.isLocal != true && model.destination?.isPlan != true
        let count = model.showsPullChanges
            ? (model.changes?.notes.filter { $0.promoted && !$0.posted && !$0.resolved && $0.answers == nil }.count ?? 0)
            : 0
        Button {
            AppCommands.run("changes.review", model)
        } label: {
            Label(count > 0 ? "Review (\(count))" : "Review", systemImage: "pencil.line")
        }
        .buttonStyle(.borderedProminent)
        .tint(RedPenTheme.vermilion)
        .disabled(!enabled)
        .help(count > 0
              ? "Post your review with \(count) queued \(count == 1 ? "note" : "notes") (⌘Return)"
              : "Post your review or approve (⌘Return)")
    }
}

extension Destination {
    var isLocal: Bool {
        if case .local = self { true } else { false }
    }

    var isPlan: Bool {
        if case .plan = self { true } else { false }
    }
}

/// Shows its content while a pull request is shown, and nothing in Local Changes, Plans, or with none selected.
private struct PullToolbarItem<Content: View>: View {
    let model: AppModel
    @ViewBuilder let content: Content

    var body: some View {
        if model.destination?.isLocal == true || model.destination?.isPlan == true || model.pull == nil {
            EmptyView()
        } else {
            content
        }
    }
}

/// Single toggle for the unified right inspector (`Tour | Agent`), with a static label so the toolbar never shifts.
private struct UnifiedInspectorToggle: View {
    let model: AppModel

    var body: some View {
        let tourEligible = (model.showsPullChanges || model.showsLocalChanges) && model.changes != nil
        let isOpen = model.agent.shown || (model.showsTour && tourEligible)
        let busy = model.agent.isBusy(for: model.pull?.agentTopic)
            || model.agent.specialists.topic != nil
            || !model.agent.validating.running.isEmpty
        Toggle(isOn: Binding(
            get: { isOpen },
            set: { open in
                if !open {
                    model.agent.shown = false
                    model.showsTour = false
                } else if model.inspectorTab == .tour && tourEligible {
                    model.showsTour = true
                } else {
                    model.agent.shown = true
                }
            }
        )) {
            HStack(spacing: 4) {
                if busy {
                    ProgressView().controlSize(.mini).scaleEffect(0.75)
                } else {
                    Image(systemName: "sidebar.right")
                }
                Text("Inspector")
            }
        }
        .help(busy ? "\(model.agent.agentName) is working… (⌥⌘A)" : "Show or hide the Tour & Agent inspector (⌥⌘A / ⌥⌘I)")
    }
}

/// Toggles the Agent inspector panel from the toolbar, with a live working indicator when the agent is answering.
struct AgentInspectorToggle: View {
    let model: AppModel

    var body: some View {
        let busy = model.agent.isBusy(for: model.pull?.agentTopic)
            || model.agent.specialists.topic != nil
            || !model.agent.validating.running.isEmpty
        Toggle(isOn: Binding(
            get: { model.agent.shown },
            set: { _ in AppCommands.run("agent.toggle", model) }
        )) {
            HStack(spacing: 4) {
                if busy {
                    ProgressView().controlSize(.mini).scaleEffect(0.75)
                } else {
                    Image(systemName: "sparkles")
                }
                Text("Agent")
            }
        }
        .help(busy ? "\(model.agent.agentName) is working… (⌥⌘A to view)" : "Show or hide the Agent panel (⌥⌘A)")
    }
}

/// Dottie-style live activity bar over the diff whenever the agent is answering on this pull request
/// (including after replying to an inline note) or specialists/validators are running.
struct DiffAgentActivityBar: View {
    let model: AppModel

    var body: some View {
        let topic = model.pull?.agentTopic
        let status = model.agent.liveStatus(for: topic)
        if let status {
            HStack(spacing: 8) {
                HStack(spacing: 6) {
                    ProgressView()
                        .controlSize(.mini)
                        .scaleEffect(0.8)
                    Text(status)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.accentColor)
                        .lineLimit(1)
                }
                .padding(.horizontal, 9)
                .padding(.vertical, 3)
                .background(Color.accentColor.opacity(0.12), in: Capsule())
                .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.24), lineWidth: 0.5))

                Spacer(minLength: 8)

                if !model.agent.shown {
                    ActionPill(title: "Show Agent", systemImage: "sparkles", tint: .accentColor) {
                        model.agent.aboutAll = false
                        model.agent.shown = true
                    }
                }
                if model.agent.isBusy(for: topic) {
                    ActionPill(title: "Stop", systemImage: "stop.fill", tint: .red) {
                        Task { await model.agent.stop(topic) }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(.bar)
            .overlay(alignment: .bottom) { Divider() }
        }
    }
}

/// The segmented switch between the description, the changes and the checks.
private struct PullShowingPicker: View {
    @Bindable var model: AppModel

    var body: some View {
        PullToolbarItem(model: model) {
            Picker("Show", selection: $model.reviewing.showing) {
                ForEach(PullShowing.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .fixedSize()
            .help("Show the description (⌘1), the changes (⌘2) or the checks (⌘3)")
        }
    }
}

/// A pull request: its description, changes, or checks, as the toolbar's switch says.
/// Keeps each tab mounted once visited for the current pull request so switching between them is instant
/// without tearing down the diff table, re-parsing Markdown, or losing scroll position.
struct PullView: View {
    @Bindable var model: AppModel
    let pull: PullRow
    @State private var visited: Set<PullShowing> = [.description]
    @State private var loadedPullKey: String?
    @State private var loadedPatchFile: String?

    var body: some View {
        let showing = model.reviewing.showing
        ZStack {
            if visited.contains(.description) || showing == .description {
                PullDetail(model: model, pull: pull)
                    .opacity(showing == .description ? 1 : 0)
                    .allowsHitTesting(showing == .description)
                    .accessibilityHidden(showing != .description)
                    .zIndex(showing == .description ? 1 : 0)
            }
            if visited.contains(.changes) || showing == .changes {
                PullChanges(model: model, pull: pull)
                    .opacity(showing == .changes ? 1 : 0)
                    .allowsHitTesting(showing == .changes)
                    .accessibilityHidden(showing != .changes)
                    .zIndex(showing == .changes ? 1 : 0)
            }
            if visited.contains(.checks) || showing == .checks {
                ChecksView(model: model, pull: pull)
                    .opacity(showing == .checks ? 1 : 0)
                    .allowsHitTesting(showing == .checks)
                    .accessibilityHidden(showing != .checks)
                    .zIndex(showing == .checks ? 1 : 0)
            }
        }
        .onChange(of: showing, initial: true) { _, next in
            visited.insert(next)
        }
        .onChange(of: pull.key) { _, _ in
            visited = [model.reviewing.showing]
        }
        .task(id: pull.key) {
            // Pre-download checks as soon as a PR is opened (stays offline during driven runs and examples).
            guard FetchState.allowed, model.checks.key != pull.key else { return }
            await model.loadChecks(pull)
        }
        .task(id: PullLoad(key: pull.key, showing: model.reviewing.showing, patchFile: model.reviewing.patchFile)) {
            guard model.reviewing.showing == .changes else { return }
            let alreadyLoaded = model.changes?.subject.pull == pull.key
                && loadedPullKey == pull.key
                && loadedPatchFile == model.reviewing.patchFile
            guard !alreadyLoaded else { return }
            loadedPullKey = pull.key
            loadedPatchFile = model.reviewing.patchFile
            await model.loadPullChanges(pull)
        }
        .sheet(isPresented: $model.reviewing.composingReview) {
            ReviewSheet(model: model, pull: pull)
        }
    }
}

private struct PullLoad: Hashable {
    let key: String
    let showing: PullShowing
    let patchFile: String?
}

struct PullChanges: View {
    @Bindable var model: AppModel
    let pull: PullRow

    var body: some View {
        Group {
            if let changes = model.changes, changes.subject.pull == pull.key {
                if changes.files.isEmpty {
                    ContentUnavailableView("No Changes", systemImage: "checkmark",
                                           description: Text("This pull request changes no files."))
                } else {
                    VStack(spacing: 0) {
                        DiffBannerHeader(model: model, pull: pull, changes: changes)
                        ChangesPane(model: model, changes: changes)
                    }
                    .frame(minWidth: 380)
                }
            } else if model.loading {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ContentUnavailableView("Couldn’t Read the Changes", systemImage: "exclamationmark.triangle",
                                       description: Text(model.error ?? ""))
            }
        }
    }
}

/// Editorial header strip over a pull request's diff: title, branch context, totals, and Unified / Split toggle.
private struct DiffBannerHeader: View {
    @Bindable var model: AppModel
    let pull: PullRow
    let changes: Changes

    var body: some View {
        let added = changes.files.reduce(0) { $0 + Int($1.added) }
        let removed = changes.files.reduce(0) { $0 + Int($1.removed) }
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(pull.title)
                        .font(.system(size: 14, weight: .semibold))
                        .lineLimit(1)
                    Text(verbatim: "\(pull.repo) #\(pull.number)")
                        .font(.caption.monospaced())
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                }
                HStack(spacing: 6) {
                    Text(verbatim: "\(pull.author) → \(pull.base)")
                        .foregroundStyle(.secondary)
                    Text("·").foregroundStyle(.tertiary)
                    Text("\(changes.files.count) \(changes.files.count == 1 ? "file" : "files")")
                        .foregroundStyle(.secondary)
                    if added > 0 {
                        Text("+\(added)")
                            .font(.caption.monospaced())
                            .foregroundStyle(RedPenTheme.diffAddText)
                    }
                    if removed > 0 {
                        Text("−\(removed)")
                            .font(.caption.monospaced())
                            .foregroundStyle(RedPenTheme.diffDelText)
                    }
                }
                .font(.caption)
                .monospacedDigit()
            }
            Spacer(minLength: 12)
            HStack(spacing: 6) {
                Button("Unified") { model.diff.split = false }
                    .buttonStyle(.plain)
                    .font(.caption.weight(model.diff.split ? .regular : .semibold))
                    .foregroundStyle(model.diff.split ? .secondary : .primary)
                Text("|").font(.caption).foregroundStyle(.quaternary)
                Button("Split") { model.diff.split = true }
                    .buttonStyle(.plain)
                    .font(.caption.weight(model.diff.split ? .semibold : .regular))
                    .foregroundStyle(model.diff.split ? .primary : .secondary)
            }
        }
        .padding(.horizontal, 18)
        .frame(height: 52)
        .background(RedPenTheme.canvasBg)
        .overlay(alignment: .bottom) {
            Rectangle().fill(RedPenTheme.hairline).frame(height: 1)
        }
    }
}

/// Your review: a verdict, a summary, and the notes added to it, which go on their lines.
struct ReviewSheet: View {
    @Bindable var model: AppModel
    let pull: PullRow
    @State private var summary = ""
    @State private var verdict = ReviewVerdict.comment
    @State private var draft: Result<ReviewDraft, Error>?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Review \(pull.repo) #\(pull.number)").font(.headline)
            Picker("Verdict", selection: $verdict) {
                ForEach(ReviewVerdict.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            TextField("Summary", text: $summary, prompt: Text("What you make of it, in Markdown"), axis: .vertical)
                .lineLimit(4...8)
                .textFieldStyle(.roundedBorder)
            notes
            if let said = model.reviewing.said {
                Text(said).font(.callout).foregroundStyle(.red)
            }
            HStack {
                Text(counted).font(.callout).foregroundStyle(.secondary)
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(model.reviewing.posting ? "Posting…" : "Post Review") {
                    Task { await model.postReview(summary: summary, verdict: verdict) }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(model.reviewing.posting || isRefused)
            }
        }
        .padding(20)
        .frame(width: 520)
        .task(id: DraftAsk(summary: summary, verdict: verdict)) {
            draft = await model.draft(summary: summary, verdict: verdict)
        }
    }

    private var notes: some View {
        let promoted = model.promotedNotes
        return VStack(alignment: .leading, spacing: 6) {
            Text(promoted.isEmpty ? "No notes added to the review" : "Notes in the review")
                .font(.subheadline).foregroundStyle(.secondary)
            if promoted.isEmpty {
                Text("Add a note with Add to Review (⌥⌘P) in the Changes menu or the note’s menu.")
                    .font(.callout).foregroundStyle(.tertiary)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(promoted, id: \.id) { note in
                            HStack(alignment: .firstTextBaseline, spacing: 6) {
                                Image(systemName: note.kind.symbol).foregroundStyle(Color(nsColor: note.kind.color))
                                Text(verbatim: "\(note.path):\(note.line)").font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                Text(note.body).lineLimit(2)
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                }
                .frame(maxHeight: 160)
                .background(Color(nsColor: .textBackgroundColor), in: .rect(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
            }
        }
    }

    private var isRefused: Bool {
        if case .failure = draft { true } else { false }
    }

    private var counted: String {
        switch draft {
        case .success(let draft):
            let folded = draft.folded > 0 ? ", \(draft.folded) in the summary as their lines have gone" : ""
            return "\(draft.comments.count) on lines\(folded)"
        case .failure(let error): return said(error)
        case nil: return ""
        }
    }
}

private struct DraftAsk: Hashable {
    let summary: String
    let verdict: ReviewVerdict
}
