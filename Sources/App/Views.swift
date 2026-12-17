import SwiftUI

struct RootView: View {
    @Bindable var model: AppModel
    @Environment(\.undoManager) private var undoManager

    var body: some View {
        NavigationSplitView(columnVisibility: $model.reviewing.columns) {
            Sidebar(model: model)
                .navigationSplitViewColumnWidth(min: 170, ideal: 200, max: 280)
                .guideTarget("sidebar")
        } content: {
            QueueColumn(model: model).guideTarget("lists")
        } detail: {
            DetailColumn(model: model).guideTarget("pull")
        }
        .toolbar {
            FetchStatus(model: model)
            PullToolbar(model: model)
        }
        .listsSheets(model)
        .triageSheets(model)
        .task {
            await model.reload()
            await model.reloadPlans()
        }
        .task {
            // Lightweight live sync for Plans and Local Changes (agent replies, tours, `Agent listening` pill).
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(1500))
                guard !Task.isCancelled else { break }
                await model.syncPlansOnce()
                if case .local = model.destination {
                    await model.syncLocalOnce()
                }
            }
        }
        .onAppear { model.undoManager = undoManager }
        .onChange(of: undoManager) { _, manager in model.undoManager = manager }
        .task(id: model.destination) {
            if case .local(let folder) = model.destination { await model.loadChanges(folder) }
            if case .plan(let id) = model.destination { await model.openPlan(id: id) }
        }
    }
}

// The columns are views of their own, so what they read (the selection, the lists) draws them again and not the
// window's root, whose toolbar SwiftUI would build again with it.

/// Which list is shown in the middle column while reviewing a pull request's changes.
enum LeftRailTab: String, CaseIterable {
    case queue
    case files
}

/// The middle column: the queue's lists, or Local Changes' files. When viewing a pull request's changes, a unified
/// `Queue | Files` switcher keeps the workspace at 3 panes max so the diff always owns center stage.
struct QueueColumn: View {
    @Bindable var model: AppModel

    private var hasPull: Bool {
        model.pull != nil
    }

    private var fileCountLabel: String {
        if let changes = model.changes, changes.subject.pull == model.selectedPull {
            return "Files (\(changes.files.count))"
        }
        return "Files"
    }

    var body: some View {
        Group {
            if case .local = model.destination {
                FileList(model: model)
            } else if case .plan = model.destination {
                PlanOutlineColumn(model: model)
            } else if model.loaded || model.error != nil {
                VStack(spacing: 0) {
                    if hasPull {
                        HStack(spacing: 8) {
                            Picker("Left Rail", selection: Binding(
                                get: { model.leftRailTab },
                                set: { tab in
                                    model.leftRailTab = tab
                                    if tab == .files && model.reviewing.showing != .changes {
                                        model.reviewing.showing = .changes
                                    }
                                }
                            )) {
                                Text("Queue (\(model.visibleSections.reduce(0) { $0 + $1.pulls.count }))")
                                    .tag(LeftRailTab.queue)
                                Text(fileCountLabel)
                                    .tag(LeftRailTab.files)
                            }
                            .pickerStyle(.segmented)
                            .labelsHidden()
                        }
                        .padding(.horizontal, 12)
                        .frame(maxWidth: .infinity)
                        .frame(height: 52)
                        .background(RedPenTheme.chromeBg)
                        .overlay(alignment: .bottom) {
                            Rectangle().fill(RedPenTheme.hairline).frame(height: 1)
                        }
                    }

                    if hasPull && model.leftRailTab == .files && model.showsPullChanges {
                        FileTree(model: model)
                    } else {
                        QueueList(model: model)
                    }
                }
            } else {
                // The list is made once there are rows, so it measures them at its real width; rows that arrive
                // in a list made empty keep one line's height.
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .navigationSplitViewColumnWidth(min: 260, ideal: 292, max: 400)
    }
}

/// The pull request, or Local Changes, with the unified right inspector (`Tour | Agent`) beside it.
struct DetailColumn: View {
    let model: AppModel

    private var inspectorShown: Binding<Bool> {
        Binding(
            get: {
                let tourEligible = (model.showsPullChanges || model.showsLocalChanges) && model.changes != nil
                return model.agent.shown || (model.showsTour && tourEligible)
            },
            set: { open in
                if !open {
                    model.agent.shown = false
                    model.showsTour = false
                } else if model.inspectorTab == .tour && (model.showsPullChanges || model.showsLocalChanges) {
                    model.showsTour = true
                } else {
                    model.agent.shown = true
                }
            }
        )
    }

    var body: some View {
        Group {
            if case .local = model.destination {
                ChangesDetail(model: model)
            } else if case .plan = model.destination {
                PlanDetailView(model: model)
            } else {
                Group {
                    if let pull = model.pull {
                        PullView(model: model, pull: pull)
                    } else {
                        ContentUnavailableView(
                            "No Pull Request Selected", systemImage: "arrow.triangle.pull",
                            description: Text("Choose one from the list."))
                    }
                }
                // Pull requests kept in tabs (`Tabs.swift`).
                .frame(minWidth: 380)
                .safeAreaInset(edge: .top, spacing: 0) { TabStrip(model: model) }
            }
        }
        .inspector(isPresented: inspectorShown) {
            ReviewInspector(model: model)
        }
        .onChange(of: model.agent.shown) { _, shown in
            if shown {
                model.inspectorTab = .agent
                // Step the sidebar aside when the inspector opens so the pull request keeps room to read.
                if model.reviewing.columns == .all {
                    model.reviewing.columns = .doubleColumn
                }
            }
        }
        .onChange(of: model.showsTour) { _, shown in
            if shown {
                model.inspectorTab = .tour
                if model.reviewing.columns == .all {
                    model.reviewing.columns = .doubleColumn
                }
            }
        }
    }
}

struct Sidebar: View {
    @Bindable var model: AppModel

    var body: some View {
        List(selection: $model.destination) {
            Section("Places") {
                ForEach(Place.allCases, id: \.self) { place in
                    if [.everything, .review, .yours].contains(place) || model.count(place) > 0 {
                        Label(place.title, systemImage: place.symbol)
                            .badge(model.count(place))
                            .tag(Destination.place(place))
                    }
                }
            }
            SavedSearchesSection(model: model)
            Section("Local Changes") {
                ForEach(model.folders, id: \.self) { folder in
                    Label(URL(filePath: folder).lastPathComponent, systemImage: "folder")
                        .help(folder)
                        .tag(Destination.local(folder))
                        .contextMenu {
                            Button("Reveal in Finder") {
                                NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: folder)])
                            }
                            Button("Remove from Sidebar", role: .destructive) {
                                model.removeFolder(folder)
                            }
                        }
                }
                CommandButton(id: "local.open", model: model, title: "Open Folder…", symbol: "plus")
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
            }
            PlansSidebarSection(model: model)
        }
    }
}

struct QueueList: View {
    @Bindable var model: AppModel

    var body: some View {
        List(selection: $model.selectedPull) {
            ForEach(model.visibleSections, id: \.sectionID) { section in
                Section {
                    ForEach(section.pulls, id: \.key) { pull in
                        PullRowView(
                            pull: pull,
                            selected: model.selectedPull == pull.key,
                            receded: section.kind == .waiting || section.kind == .following || section.kind == .drafts
                        )
                            .tag(pull.key)
                            .swipeActions(edge: .trailing) {
                                Button("Dismiss", systemImage: "checkmark") { run("pull.dismiss", on: pull) }
                                    .tint(.green)
                                Button("Snooze", systemImage: "moon.zzz") { run("pull.snooze-tomorrow", on: pull) }
                                    .tint(.indigo)
                            }
                    }
                } header: {
                    SectionHeading(section: section)
                }
            }
        }
        .listStyle(.inset)
        .scrollContentBackground(.hidden)
        .background(RedPenTheme.chromeBg)
        // A List made with no rows keeps one line's height for rows that arrive later, as a first pick into empty
        // lists does, so it's made again once it has some.
        .id(model.visibleSections.isEmpty)
        .contextMenu(forSelectionType: String.self) { keys in
            // The Pull Request menu's commands, on the row clicked, which may not be the one selected.
            if let pull = model.sections.flatMap(\.pulls).first(where: { keys.contains($0.key) }) {
                CommandMenuContent(spot: .pullRequest, context: CommandContext(model: model, row: pull), rowMenu: true)
            }
        }
        .searchable(text: $model.search, tokens: Bindable(model.lists).tokens, isPresented: $model.searchFocused,
                    placement: .sidebar, prompt: "Filter pull requests") { TokenLabel(token: $0) }
        .searchSuggestions { FilterSuggestions(model: model) }
        // A filter typed whole becomes a token, as the GPUI app's filter bar makes a pill.
        .onChange(of: model.search) { model.absorbTokens() }
        .onChange(of: model.lists.tokens) { old, _ in model.tokensChanged(from: old) }
        .onSubmit(of: .search) { model.absorbTokens(all: true) }
        // Delete dismisses the selected row and ⌘C copies its link, as they act on a selection anywhere on the Mac.
        .onDeleteCommand { dismissSelected() }
        .onKeyPress(keys: [.delete, .deleteForward]) { _ in
            dismissSelected()
            return .handled
        }
        .onCopyCommand {
            guard let pull = model.pull else { return [] }
            return [NSItemProvider(object: pull.url as NSString)]
        }
        .navigationTitle(model.listTitle)
        // What the lists are doing goes in a bar under them: the toolbar over a column this narrow has no room for it.
        .safeAreaInset(edge: .bottom, spacing: 0) { QueueStatus(model: model) }
        .overlay {
            if let error = model.error {
                ContentUnavailableView("Couldn’t Read the Lists", systemImage: "exclamationmark.triangle",
                                       description: Text(error))
            } else if model.visibleSections.isEmpty && !model.filterText.isEmpty {
                ContentUnavailableView.search(text: model.filterText)
            }
        }
    }
}

/// The bar under the lists: the step a refresh is on, or what triage last said, or how many are listed; when they
/// were last fetched, and a warning when an Account didn't answer.
struct QueueStatus: View {
    let model: AppModel
    @State private var showsProblems = false

    var body: some View {
        let fetch = model.fetch
        let line = fetch.line ?? model.triage.said
            ?? QueueList.counted(model.visibleSections.reduce(0) { $0 + $1.pulls.count })
        HStack(spacing: 6) {
            if fetch.refreshing { ProgressView().controlSize(.mini) }
            Text(line)
                .lineLimit(1)
                .truncationMode(.tail)
                .help(line)
            Spacer(minLength: 8)
            if !fetch.problems.isEmpty {
                Button { showsProblems.toggle() } label: {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                }
                .buttonStyle(.plain)
                .help(fetch.problems.joined(separator: "\n"))
                .accessibilityLabel("Not every Account answered")
                .popover(isPresented: $showsProblems) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Couldn’t Refresh").font(.headline)
                        ForEach(fetch.problems, id: \.self) { problem in
                            Text(problem).textSelection(.enabled)
                        }
                    }
                    .padding()
                    .frame(maxWidth: 360, alignment: .leading)
                }
            }
            if !fetch.refreshing, let last = fetch.last {
                // Room permitting: the count matters more than the time.
                ViewThatFits {
                    Text("Updated \(last.formatted(date: .omitted, time: .shortened))")
                    EmptyView()
                }
            }
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .monospacedDigit()
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}

extension QueueList {
    /// The status bar's count, one or many.
    static func counted(_ rows: Int) -> String { rows == 1 ? "1 pull request" : "\(rows) pull requests" }

    fileprivate func dismissSelected() {
        AppCommands.run("pull.dismiss", model)
    }

    /// Runs a command on `pull`, the row swiped, rather than the one selected.
    fileprivate func run(_ id: String, on pull: PullRow) {
        AppCommands.command(id)?.perform(in: CommandContext(model: model, row: pull))
    }
}

struct PullRowView: View {
    let pull: PullRow
    var selected = false
    var receded = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Group {
                if pull.state == .open { CheckMark(state: pull.checks) } else { PullStateMark(state: pull.state) }
            }
            .frame(width: 14)
            VStack(alignment: .leading, spacing: 2.5) {
                HStack(alignment: .firstTextBaseline) {
                    Text(pull.title).fontWeight(.semibold).lineLimit(1)
                    Spacer(minLength: 8)
                    Text(Date(timeIntervalSince1970: TimeInterval(pull.activity)),
                         format: .relative(presentation: .numeric, unitsStyle: .narrow))
                        .font(.caption).foregroundStyle(.tertiary).monospacedDigit().fixedSize()
                }
                HStack(spacing: 4) {
                    Text(pull.repo).lineLimit(1)
                    Text(verbatim: "#\(pull.number)").font(.caption.monospaced()).foregroundStyle(.tertiary)
                    Text(verbatim: "· \(pull.author)").lineLimit(1)
                }
                .font(.callout)
                .foregroundStyle(.secondary)
                HStack(spacing: 6) {
                    Text(pull.reason)
                        .font(.caption.weight(pull.changed ? .medium : .regular))
                        .foregroundStyle(pull.changed ? RedPenTheme.vermilion : .secondary)
                        .lineLimit(1)
                        .layoutPriority(1)
                    if pull.findings > 0 {
                        Text("\(pull.findings) Findings")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(RedPenTheme.vermilion)
                            .fixedSize()
                    }
                    ForEach(pull.labels.prefix(2), id: \.name) { LabelChip(label: $0) }
                    RowTriage(pull: pull)
                }
            }
        }
        .padding(.vertical, 5)
        .padding(.leading, 6)
        .overlay(alignment: .leading) {
            if selected {
                RoundedRectangle(cornerRadius: 2, style: .continuous)
                    .fill(RedPenTheme.vermilion)
                    .frame(width: 3)
                    .padding(.vertical, 3)
            }
        }
        .opacity(receded && !selected ? 0.78 : 1)
        // A list on the Mac otherwise gives a row the height of one line of text, and the rest is cut off.
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct CheckMark: View {
    let state: CheckState

    var body: some View {
        switch state {
        case .failing: Image(systemName: "xmark.circle.fill").foregroundStyle(.red).help("Checks failing")
        case .pending: Image(systemName: "clock").foregroundStyle(.orange).help("Checks running")
        case .passing: Image(systemName: "checkmark.circle").foregroundStyle(.green).help("Checks passing")
        case .none: Color.clear.frame(height: 1)
        }
    }
}

struct LabelChip: View {
    let label: PullLabel

    var body: some View {
        HStack(spacing: 3) {
            Circle().fill(Color(rgb: label.rgb)).frame(width: 6, height: 6)
            Text(label.name).font(.caption).lineLimit(1)
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 1)
        .background(.quaternary, in: .capsule)
    }
}

extension Color {
    init(rgb: UInt32) {
        self.init(
            red: Double((rgb >> 16) & 0xff) / 255, green: Double((rgb >> 8) & 0xff) / 255,
            blue: Double(rgb & 0xff) / 255)
    }
}

func copy(_ text: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
}

struct PullDetail: View {
    let model: AppModel
    let pull: PullRow
    @State private var said: [Said]?
    @State private var showsBots = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text(pull.title).font(.title2).fontWeight(.semibold).textSelection(.enabled)
                HStack(spacing: 6) {
                    if pull.checks != .none { CheckMark(state: pull.checks).fixedSize() }
                    Text(verbatim: "\(pull.repo) #\(pull.number) by \(pull.author)").textSelection(.enabled)
                    PullStateMark(state: pull.state, words: true)
                    if pull.conflicts {
                        Label("Conflicts", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    }
                }
                .foregroundStyle(.secondary)
                BranchPill(branch: pull.branch, base: pull.base)
                PullActionPills(model: model, pull: pull)
                if !pull.labels.isEmpty {
                    WrapLayout(spacing: 6) { ForEach(pull.labels, id: \.name) { LabelChip(label: $0) } }
                }
                PullFacts(model: model, pull: pull)
                Divider()
                if pull.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text("No description.").foregroundStyle(.secondary)
                } else {
                    MarkdownView(pull.body)
                }
                Conversation(said: said, showsBots: $showsBots)
            }
            .frame(maxWidth: 720, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(24)
        }
        .background(Color(nsColor: .textBackgroundColor))
        .task(id: pull.key) { said = await model.conversation(pull) }
    }
}

/// Interactive branch pill: shows `branch → base` and copies the branch name on click.
struct BranchPill: View {
    let branch: String
    let base: String
    @State private var hovered = false
    @State private var copied = false

    var body: some View {
        Button {
            copy(branch)
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(1.4))
                copied = false
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: copied ? "checkmark" : "arrow.triangle.branch")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(copied ? .green : .secondary)
                Text(verbatim: "\(branch) → \(base)")
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if copied {
                    Text("Copied")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.green)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 3.5)
            .background(
                Color.primary.opacity(hovered ? 0.08 : 0.045),
                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)
            )
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help("Click to copy branch name “\(branch)”")
    }
}

/// Dottie-style quick-action pills under the pull request header for frequent actions and navigation.
struct PullActionPills: View {
    let model: AppModel
    let pull: PullRow
    @State private var copiedLink = false

    var body: some View {
        WrapLayout(spacing: 6) {
            ActionPill(title: "Changes", systemImage: "doc.text.magnifyingglass", tint: .accentColor) {
                model.reviewing.showing = .changes
            }
            ActionPill(title: "Checks", systemImage: checkSymbol, tint: checkTint) {
                model.reviewing.showing = .checks
            }
            ActionPill(title: "Ask Agent", systemImage: "sparkles", tint: .purple) {
                model.agent.aboutAll = false
                model.agent.shown = true
            }
            ActionPill(title: "Open in Browser", systemImage: "arrow.up.forward.square") {
                AppCommands.run("pull.open-browser", model)
            }
            ActionPill(title: copiedLink ? "Copied Link" : "Copy Link",
                       systemImage: copiedLink ? "checkmark" : "link",
                       tint: copiedLink ? .green : nil) {
                copy(pull.url)
                copiedLink = true
                Task {
                    try? await Task.sleep(for: .seconds(1.4))
                    copiedLink = false
                }
            }
            ActionPill(title: "Mark…", systemImage: "tag") {
                AppCommands.run("mark.other", model)
            }
        }
    }

    private var checkSymbol: String {
        switch pull.checks {
        case .failing: "xmark.circle.fill"
        case .pending: "clock.fill"
        case .passing: "checkmark.circle.fill"
        case .none: "checkmark.seal"
        }
    }

    private var checkTint: Color? {
        switch pull.checks {
        case .failing: .red
        case .pending: .orange
        case .passing: .green
        case .none: nil
        }
    }
}

/// Tactile capsule action pill matching Dottie's bar controls.
struct ActionPill: View {
    let title: String
    let systemImage: String
    var tint: Color? = nil
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4.5) {
                Image(systemName: systemImage)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(tint ?? .secondary)
                Text(title)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
            }
            .padding(.horizontal, 8.5)
            .padding(.vertical, 4)
            .background(
                (tint != nil && hovered ? tint!.opacity(0.14) : Color.primary.opacity(hovered ? 0.09 : 0.05)),
                in: Capsule()
            )
            .overlay(
                Capsule()
                    .strokeBorder(tint != nil ? tint!.opacity(0.22) : Color.primary.opacity(0.08), lineWidth: 0.5)
            )
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
    }
}

/// Shares the selected pull request's address. It reads the selection itself, so the toolbar keeps one item.
struct PullShareLink: View {
    let model: AppModel

    var body: some View {
        let pull = model.pull
        ShareLink(item: pull.flatMap { URL(string: $0.url) } ?? URL(filePath: "/"), subject: Text(pull?.title ?? ""))
            .disabled(pull == nil)
    }
}

/// What was said on a pull request, as Red Pen last kept it. Bots' comments are folded away unless asked for.
struct Conversation: View {
    let said: [Said]?
    @Binding var showsBots: Bool

    var body: some View {
        let all = said ?? []
        let bots = all.filter(\.bot).count
        let shown = showsBots ? all : all.filter { !$0.bot }
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Conversation").font(.headline)
                Spacer()
                if bots > 0 {
                    Toggle("Show \(bots) from bots", isOn: $showsBots).toggleStyle(.checkbox).font(.callout)
                }
            }
            .padding(.top, 16)
            if said == nil {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Loading conversation…")
                }
                .font(.callout).foregroundStyle(.secondary)
            } else if shown.isEmpty {
                Text("Nothing said yet.").font(.callout).foregroundStyle(.secondary)
            }
            ForEach(shown.indices, id: \.self) { index in
                SaidView(said: shown[index])
            }
        }
    }
}

struct SaidView: View {
    let said: Said

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(said.author).fontWeight(.semibold)
                switch said.kind {
                case .review(let verdict):
                    Text(verdict).font(.caption).padding(.horizontal, 6).padding(.vertical, 1)
                        .background(verdictColor(verdict).opacity(0.18), in: .capsule)
                case .inline(let path, let line):
                    Text(line.map { "\(path):\($0)" } ?? path).font(.caption.monospaced()).foregroundStyle(.secondary)
                case .reply:
                    EmptyView()
                }
                Spacer()
                Text(Date(timeIntervalSince1970: TimeInterval(said.at)), format: .relative(presentation: .named))
                    .font(.caption).foregroundStyle(.secondary)
            }
            if !said.body.isEmpty { MarkdownView(said.body) }
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(.separator))
        .opacity(said.bot ? 0.75 : 1)
    }

    private func verdictColor(_ verdict: String) -> Color {
        switch verdict {
        case "Approved": .green
        case "Changes requested": .red
        default: .secondary
        }
    }
}

/// Wraps chips onto as many lines as needed within the available width.
struct WrapLayout: Layout {
    var spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(in: proposal.width ?? .infinity, subviews: subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let positions = arrange(in: bounds.width, subviews: subviews).positions
        for (subview, origin) in zip(subviews, positions) {
            subview.place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y), proposal: .unspecified)
        }
    }

    private func arrange(in width: CGFloat, subviews: Subviews) -> (size: CGSize, positions: [CGPoint]) {
        var positions: [CGPoint] = []
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        var maxWidth: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            positions.append(CGPoint(x: x, y: y))
            rowHeight = max(rowHeight, size.height)
            x += size.width + spacing
            maxWidth = max(maxWidth, x - spacing)
        }
        return (CGSize(width: maxWidth, height: y + rowHeight), positions)
    }
}

struct FileList: View {
    @Bindable var model: AppModel

    var body: some View {
        if model.conflicts.shown(in: model) {
            ConflictList(model: model)
        } else {
            FileTree(model: model)
                .navigationTitle(model.changes?.subject.name ?? "Local Changes")
                .navigationSubtitle(model.changes.map { "against \($0.subject.base)" } ?? "")
        }
    }
}

struct ChangesDetail: View {
    @Bindable var model: AppModel

    var body: some View {
        Group {
            if model.conflicts.shown(in: model) {
                ConflictsPane(model: model)
            } else if let changes = model.changes, let folder = changes.folder, model.destination == .local(folder) {
                if changes.files.isEmpty {
                    ContentUnavailableView("No Changes", systemImage: "checkmark",
                                           description: Text("This branch matches \(changes.subject.base)."))
                } else {
                    ChangesPane(model: model, changes: changes)
                }
            } else if model.loading {
                ProgressView()
            } else {
                ContentUnavailableView("Couldn’t Read the Changes", systemImage: "exclamationmark.triangle",
                                       description: Text(model.error ?? ""))
            }
        }
        .toolbar {
            let inConflicts = model.conflicts.shown(in: model)
            if let listener = model.live.localListener, !inConflicts {
                AgentListeningPill(listener: listener)
            }
            if model.live.localUpdatedOnDisk, !inConflicts, case .local(let folder) = model.destination {
                Button("Changes updated", systemImage: "arrow.triangle.2.circlepath") {
                    Task { await model.loadChanges(folder) }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Files changed on disk — click to reload Local Changes")
            }
            // View › Show or Hide the Tour, ⌥⌘I, as a toggle.
            Toggle("Tour", systemImage: "map", isOn: Binding(
                get: { model.showsTour }, set: { _ in AppCommands.run("changes.tour", model) }))
                .disabled(inConflicts)
                .help("Show or hide the agent's tour of these changes")
            CommandButton(id: "local.reload", model: model, title: "Reload", symbol: "arrow.clockwise")
            CommandButton(id: "changes.review", model: model, title: "Send a Round", symbol: "paperplane")
                .disabled(inConflicts)
                .help("Send your notes to the agent writing these changes (⌘Return)")
            AgentInspectorToggle(model: model)
        }
        .sheet(isPresented: Bindable(model.rounds).composing) { RoundSheet(model: model, round: model.rounds) }
        // A clone stopped on a merge or a rebase shows its conflicts in place of its changes (`Conflicts.swift`).
        .task(id: ConflictsRead(destination: model.destination, version: model.changes?.version)) {
            if case .local(let folder) = model.destination { await model.readConflicts(folder) }
        }
    }
}
