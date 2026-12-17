import AppKit
import SwiftUI

/// Green status pill shown in Local Changes and Plan Review whenever an agent is actively waiting (`wait_for_round`,
/// `wait_for_plan_review`, or `redpen poll`).
struct AgentListeningPill: View {
    let listener: LiveListener

    var body: some View {
        HStack(spacing: 5) {
            Circle()
                .fill(.green)
                .frame(width: 7, height: 7)
            Text(listener.agent == "Agent" ? "Agent listening" : "\(listener.agent) listening")
                .font(.caption.weight(.medium))
                .foregroundStyle(.primary)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(.green.opacity(0.14), in: Capsule())
        .overlay(Capsule().strokeBorder(.green.opacity(0.35), lineWidth: 0.5))
        .help("An agent (pid \(listener.pid)) is waiting for your next round of feedback.")
    }
}

extension PlanStatus {
    var title: String {
        switch self {
        case .reviewing: "Reviewing"
        case .approved: "Approved"
        case .needsChanges: "Needs Changes"
        case .commented: "Commented"
        }
    }

    var symbol: String {
        switch self {
        case .reviewing: "doc.text"
        case .approved: "checkmark.circle.fill"
        case .needsChanges: "exclamationmark.circle.fill"
        case .commented: "text.bubble.fill"
        }
    }

    var tint: Color {
        switch self {
        case .reviewing: RedPenTheme.vermilion
        case .approved: RedPenTheme.ok
        case .needsChanges: RedPenTheme.tourInk
        case .commented: RedPenTheme.forgeInk
        }
    }
}

/// Sidebar section for Plan Review sessions.
struct PlansSidebarSection: View {
    @Bindable var model: AppModel

    var body: some View {
        Section("Plans") {
            ForEach(model.live.plans, id: \.id) { plan in
                HStack(spacing: 6) {
                    Image(systemName: plan.status.symbol)
                        .foregroundStyle(plan.status.tint)
                    Text(plan.title)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    if plan.listening {
                        Circle()
                            .fill(.green)
                            .frame(width: 6, height: 6)
                            .help("Agent listening")
                    }
                }
                .badge(Int(plan.openNotes))
                .tag(Destination.plan(plan.id))
                .contextMenu {
                    if let file = plan.filePath {
                        Button("Reveal in Finder") {
                            NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: file)])
                        }
                    }
                    Button("Remove Plan", role: .destructive) {
                        Task { await model.deletePlan(plan.id) }
                    }
                }
            }
            CommandButton(id: "plan.open", model: model, title: "Open Plan…", symbol: "plus")
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
        }
    }
}

/// One block of a Markdown plan, with its 1-based starting line number so notes anchor cleanly.
struct PlanBlock: Identifiable, Equatable {
    let id: Int
    let startLine: UInt32
    let markdown: String
    let quote: String
    let isHeading: Bool
}

/// Splits Markdown into annotatable blocks (headings, fenced code blocks, paragraphs/lists) with line numbers.
func parsePlanBlocks(_ markdown: String) -> [PlanBlock] {
    let lines = markdown.components(separatedBy: "\n")
    var blocks: [PlanBlock] = []
    var current: [String] = []
    var blockStart: Int = 1
    var inFence = false

    func flush() {
        let joined = current.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !joined.isEmpty else {
            current.removeAll()
            return
        }
        let firstLine = current.first(where: { !$0.trimmingCharacters(in: .whitespaces).isEmpty }) ?? joined
        let quote = String(firstLine.trimmingCharacters(in: .whitespaces).prefix(120))
        let isHeading = firstLine.trimmingCharacters(in: .whitespaces).hasPrefix("#")
        blocks.append(PlanBlock(id: blocks.count, startLine: UInt32(blockStart), markdown: joined, quote: quote, isHeading: isHeading))
        current.removeAll()
    }

    for (index, line) in lines.enumerated() {
        let lineNo = index + 1
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
            if !inFence {
                if !current.isEmpty { flush() }
                blockStart = lineNo
                inFence = true
                current.append(line)
            } else {
                current.append(line)
                inFence = false
                flush()
            }
            continue
        }
        if inFence {
            current.append(line)
            continue
        }
        if trimmed.isEmpty {
            flush()
            continue
        }
        if trimmed.hasPrefix("#") {
            flush()
            blockStart = lineNo
            current.append(line)
            flush()
            continue
        }
        if current.isEmpty { blockStart = lineNo }
        current.append(line)
    }
    flush()
    return blocks
}

/// Middle column when a Plan Review is open: outline of headings and all notes/questions on the plan.
struct PlanOutlineColumn: View {
    @Bindable var model: AppModel

    var body: some View {
        if let plan = model.live.activePlan {
            let blocks = parsePlanBlocks(plan.markdown)
            let headings = blocks.filter(\.isHeading)
            let roots = plan.notes.filter { $0.replyTo == nil }
            List {
                if !headings.isEmpty {
                    Section("Outline") {
                        ForEach(headings) { heading in
                            let clean = heading.quote.drop(while: { $0 == "#" || $0 == " " })
                            Text(verbatim: String(clean))
                                .font(.callout)
                                .lineLimit(1)
                        }
                    }
                }
                Section("Notes (\(roots.filter { !$0.resolved }.count) open)") {
                    if roots.isEmpty {
                        Text("Click any block in the plan to add a note.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    ForEach(roots, id: \.id) { note in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 4) {
                                Image(systemName: note.ink.symbol)
                                    .foregroundStyle(Color(nsColor: note.ink.color))
                                Text("#\(note.id) · \(note.by)")
                                    .font(.caption.weight(.medium))
                                Spacer()
                                if note.resolved {
                                    Text("Resolved").font(.caption2).foregroundStyle(.secondary)
                                } else if note.sent {
                                    Text("Sent").font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                            Text(note.body)
                                .font(.callout)
                                .lineLimit(2)
                                .foregroundStyle(note.resolved ? .secondary : .primary)
                        }
                        .padding(.vertical, 2)
                    }
                }
            }
            .listStyle(.inset)
            .navigationTitle(plan.title)
            .navigationSubtitle("rev \(plan.revision) · \(plan.status.title)")
        } else {
            ContentUnavailableView("No Plan Open", systemImage: "doc.text")
        }
    }
}

/// Detail column for reviewing and annotating a Markdown plan live.
struct PlanDetailView: View {
    @Bindable var model: AppModel
    @State private var composingBlockId: Int?
    @State private var composingGeneral = false
    @State private var composingQuote: String?
    @State private var composingSuggesting = false
    @State private var draftBody = ""
    @State private var draftSuggestion = ""
    @State private var draftInk = NoteInk.consider
    @State private var replyingTo: Int64?
    @State private var replyBody = ""
    /// Current text selection inside a plan block, for the shared floating selection toolbar.
    @State private var selectedBlockId: Int?
    @State private var selectedText = ""
    @State private var selectedRect: CGRect = .zero

    var body: some View {
        Group {
            if let plan = model.live.activePlan {
                let blocks = parsePlanBlocks(plan.markdown)
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        header(plan)
                        Divider()
                        ForEach(blocks) { block in
                            blockView(block, in: plan, allBlocks: blocks)
                        }
                        generalNotesSection(plan, allBlocks: blocks)
                    }
                    .padding(.horizontal, 36)
                    .padding(.vertical, 28)
                    .frame(maxWidth: 740, alignment: .leading)
                    .frame(maxWidth: .infinity, alignment: .center)
                }
                .background(RedPenTheme.canvasBg)
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    unsentBar(plan)
                }
            } else {
                ContentUnavailableView("No Plan Selected", systemImage: "doc.text",
                                       description: Text("Open a Markdown plan or have an agent call open_plan."))
            }
        }
        .toolbar {
            if let listener = model.live.activePlan?.listening {
                AgentListeningPill(listener: listener)
            }
            if model.live.activePlan?.filePath != nil {
                Button("Reload", systemImage: "arrow.clockwise") {
                    Task { await model.reloadActivePlanFromDisk() }
                }
                .help("Reload this plan from disk")
            }
            Button("Add Note", systemImage: "plus.bubble") {
                composingBlockId = nil
                composingGeneral.toggle()
            }
            .disabled(model.live.activePlan == nil)
            Button("Approve", systemImage: "checkmark.circle") {
                model.openPlanRound(verdict: .approve)
            }
            .disabled(model.live.activePlan == nil)
            CommandButton(id: "changes.review", model: model, title: "Send a Round", symbol: "paperplane")
                .help("Send your notes and verdict to the agent (⌘Return)")
            AgentInspectorToggle(model: model)
        }
        .sheet(isPresented: Bindable(model.live).composingRound) {
            PlanRoundSheet(model: model, live: model.live)
        }
        .alert("Plan Review", isPresented: Binding(
            get: { model.live.problem != nil }, set: { if !$0 { model.live.problem = nil } }
        )) {
            Button("OK", role: .cancel) { model.live.problem = nil }
        } message: {
            Text(model.live.problem ?? "")
        }
    }

    private func header(_ plan: PlanView) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(plan.title)
                    .font(.system(.title, design: .serif).weight(.semibold))
                Text("rev \(plan.revision)")
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(RedPenTheme.surfaceSubtle, in: Capsule())
                    .overlay(Capsule().strokeBorder(RedPenTheme.hairline, lineWidth: 0.5))
                HStack(spacing: 5) {
                    if plan.status == .reviewing {
                        Circle().fill(RedPenTheme.vermilion).frame(width: 6, height: 6)
                    } else {
                        Image(systemName: plan.status.symbol)
                    }
                    Text(plan.status.title)
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(plan.status.tint)
                .padding(.horizontal, 8)
                .padding(.vertical, 2.5)
                .background(plan.status.tint.opacity(0.12), in: Capsule())
                if plan.pendingRound {
                    Text("Round waiting for agent")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            if let file = plan.filePath {
                Text(verbatim: (file as NSString).abbreviatingWithTildeInPath)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// Notes anchored to `block` (by line range or matching quote).
    private func notesFor(block: PlanBlock, in plan: PlanView, allBlocks: [PlanBlock]) -> [PlanNote] {
        let nextStart = allBlocks.first(where: { $0.id == block.id + 1 })?.startLine ?? UInt32.max
        return plan.notes.filter { note in
            guard note.replyTo == nil else { return false }
            if let line = note.line {
                return line >= block.startLine && line < nextStart
            }
            if let quote = note.quote, !quote.isEmpty {
                return block.markdown.localizedCaseInsensitiveContains(quote)
            }
            return false
        }
    }

    /// Bottom bar shown whenever there are unsent notes, replies, or selected option answers on the plan.
    @ViewBuilder
    private func unsentBar(_ plan: PlanView) -> some View {
        let unsent = plan.notes.filter { !$0.resolved && !$0.sent && ($0.by == "you" || !$0.selectedOptions.isEmpty) }.count
        if unsent > 0 {
            HStack(spacing: 12) {
                Image(systemName: "paperplane.circle.fill")
                    .foregroundStyle(Color.accentColor)
                Text(unsent == 1 ? "1 unsent response ready for the agent" : "\(unsent) unsent responses ready for the agent")
                    .font(.callout.weight(.medium))
                Spacer()
                Button("Approve") {
                    model.openPlanRound(verdict: .approve)
                }
                Button("Send to Agent") {
                    model.openPlanRound(verdict: .requestChanges)
                }
                .buttonStyle(.borderedProminent)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 10)
            .background(.bar)
            .overlay(alignment: .top) { Divider() }
        }
    }

    @ViewBuilder
    private func blockView(_ block: PlanBlock, in plan: PlanView, allBlocks: [PlanBlock]) -> some View {
        let attached = notesFor(block: block, in: plan, allBlocks: allBlocks)
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                SelectablePlanBlock(markdown: block.markdown) { text, rect in
                    if !text.isEmpty {
                        selectedBlockId = block.id
                        selectedText = text
                        selectedRect = rect
                    } else if selectedBlockId == block.id {
                        selectedText = ""
                        selectedRect = .zero
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Button {
                    if composingBlockId == block.id {
                        composingBlockId = nil
                    } else {
                        composingGeneral = false
                        composingBlockId = block.id
                        composingQuote = block.quote
                        composingSuggesting = false
                        draftBody = ""
                        draftSuggestion = ""
                    }
                } label: {
                    Image(systemName: "plus.bubble")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless)
                .help("Add a note on this block (or highlight text to comment, replace, or delete)")
            }
            .padding(8)
            .background(
                composingBlockId == block.id ? RedPenTheme.vermilionSoft : Color.clear,
                in: RoundedRectangle(cornerRadius: 8)
            )
            .overlay(alignment: .topLeading) {
                if selectedBlockId == block.id && !selectedText.isEmpty && composingBlockId != block.id {
                    FloatingSelectionBar(
                        actions: [
                            SelectionAction(id: "copy", symbol: "doc.on.doc", help: "Copy selection") {
                                copy(selectedText)
                                selectedText = ""
                            },
                            SelectionAction(
                                id: "explain", symbol: "sparkles", help: "Explain with Agent", tint: .purple,
                                menuItems: {
                                    let profiles = NativeState.shared.stored.agentProfiles
                                    guard !profiles.isEmpty else { return [] }
                                    let runExplain: (NativeState.AgentProfile?) -> Void = { picked in
                                        let quote = selectedText
                                        selectedText = ""
                                        let quoted = quote.replacingOccurrences(of: "\n", with: "\n> ")
                                        model.inspectorTab = .agent
                                        model.agent.shown = true
                                        model.agent.send(
                                            "Explain this part of the plan:\n\n> \(quoted)",
                                            topic: model.agentTopic,
                                            profile: picked ?? NativeState.shared.profile(for: "explain")
                                        )
                                    }
                                    return [SelectionMenuItem(id: "default", title: "Explain (Default)") { runExplain(nil) }]
                                        + profiles.map { profile in
                                            SelectionMenuItem(id: profile.id, title: "Explain with \(profile.name)") {
                                                runExplain(profile)
                                            }
                                        }
                                }()
                            ) {
                                let quote = selectedText
                                selectedText = ""
                                let quoted = quote.replacingOccurrences(of: "\n", with: "\n> ")
                                model.inspectorTab = .agent
                                model.agent.shown = true
                                model.agent.send(
                                    "Explain this part of the plan:\n\n> \(quoted)",
                                    topic: model.agentTopic,
                                    profile: NativeState.shared.profile(for: "explain")
                                )
                            },
                            SelectionAction(
                                id: "delete", symbol: "trash", help: "Mark for deletion",
                                tint: RedPenTheme.vermilion, dividerBefore: true
                            ) {
                                let quote = selectedText
                                selectedText = ""
                                Task {
                                    await model.addPlanNote(
                                        quote: quote, line: block.startLine, ink: .wrong,
                                        body: "Delete this.", suggestion: "")
                                }
                            },
                            SelectionAction(
                                id: "comment", symbol: "text.bubble", help: "Comment on selection",
                                tint: RedPenTheme.tourInk
                            ) {
                                composingGeneral = false
                                composingBlockId = block.id
                                composingQuote = selectedText
                                composingSuggesting = false
                                draftInk = .consider
                                draftBody = ""
                                draftSuggestion = ""
                            },
                            SelectionAction(
                                id: "suggest", symbol: "bolt.fill", help: "Suggest replacement",
                                tint: RedPenTheme.tourInk
                            ) {
                                composingGeneral = false
                                composingBlockId = block.id
                                composingQuote = selectedText
                                composingSuggesting = true
                                draftInk = .consider
                                draftBody = ""
                                draftSuggestion = selectedText
                            },
                            SelectionAction(
                                id: "approve", symbol: "hand.thumbsup.fill", help: "Looks good",
                                tint: RedPenTheme.ok
                            ) {
                                let quote = selectedText
                                selectedText = ""
                                Task {
                                    await model.addPlanNote(
                                        quote: quote, line: block.startLine, ink: .note,
                                        body: "Looks good.", suggestion: nil)
                                }
                            },
                        ],
                        onDismiss: { selectedText = "" }
                    )
                    .fixedSize()
                    .offset(x: max(8, selectedRect.midX - 96), y: max(-42, selectedRect.minY - 38))
                    .transition(.opacity.combined(with: .scale(scale: 0.96)))
                }
            }
            .zIndex(selectedBlockId == block.id && !selectedText.isEmpty ? 20 : 0)

            if composingBlockId == block.id {
                noteComposer(quote: composingQuote ?? block.quote, line: block.startLine) {
                    composingBlockId = nil
                    composingQuote = nil
                    composingSuggesting = false
                    selectedText = ""
                }
            }

            ForEach(attached, id: \.id) { note in
                planNoteCard(note, in: plan)
            }
        }
    }

    @ViewBuilder
    private func generalNotesSection(_ plan: PlanView, allBlocks: [PlanBlock]) -> some View {
        let anchoredIds = Set(allBlocks.flatMap { notesFor(block: $0, in: plan, allBlocks: allBlocks).map(\.id) })
        let unanchored = plan.notes.filter { $0.replyTo == nil && !anchoredIds.contains($0.id) }
        if composingGeneral || !unanchored.isEmpty {
            Divider().padding(.top, 8)
            VStack(alignment: .leading, spacing: 10) {
                Text("General Notes").font(.headline)
                if composingGeneral {
                    noteComposer(quote: nil, line: nil) {
                        composingGeneral = false
                    }
                }
                ForEach(unanchored, id: \.id) { note in
                    planNoteCard(note, in: plan)
                }
            }
        }
    }

    private func noteComposer(quote: String?, line: UInt32?, onClose: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let quote, !quote.isEmpty {
                Text("“\(quote)”")
                    .font(.caption.italic())
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            HStack(spacing: 6) {
                Picker("Ink", selection: $draftInk) {
                    ForEach([NoteInk.wrong, .consider, .note], id: \.self) { ink in
                        Label(ink.title, systemImage: ink.symbol).tag(ink)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(maxWidth: 280)
                if quote != nil {
                    Toggle("Suggest replacement", isOn: $composingSuggesting)
                        .toggleStyle(.checkbox)
                        .font(.caption)
                        .onChange(of: composingSuggesting) { _, on in
                            if on && draftSuggestion.isEmpty { draftSuggestion = quote ?? "" }
                        }
                }
                Spacer()
                Button("Cancel") { onClose() }
                Button("Add Note") {
                    let body = draftBody
                    let ink = draftInk
                    let suggestion: String? = composingSuggesting ? draftSuggestion : nil
                    draftBody = ""
                    draftSuggestion = ""
                    onClose()
                    Task {
                        await model.addPlanNote(
                            quote: quote, line: line, ink: ink, body: body, suggestion: suggestion)
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(draftBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !composingSuggesting)
            }
            if composingSuggesting {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Replacement text (leave empty to delete)").font(.caption).foregroundStyle(.secondary)
                    TextField("Replacement", text: $draftSuggestion, prompt: Text("New text…"), axis: .vertical)
                        .font(.callout.monospaced())
                        .lineLimit(2...6)
                        .textFieldStyle(.roundedBorder)
                }
            }
            TextField("Note", text: $draftBody, prompt: Text(composingSuggesting ? "Why? (optional)" : "Write your note or question…"), axis: .vertical)
                .lineLimit(2...6)
                .textFieldStyle(.roundedBorder)
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
    }

    private func planNoteCard(_ note: PlanNote, in plan: PlanView) -> some View {
        let replies = plan.notes.filter { $0.replyTo == note.id }
        let accent: Color = if note.ink == .note {
            note.by == "you" ? RedPenTheme.vermilion : RedPenTheme.forgeInk
        } else {
            Color(nsColor: note.ink.color)
        }
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: note.ink.symbol).foregroundStyle(accent)
                Text("#\(note.id) \(note.ink.title) · \(note.by)")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(accent)
                if note.sent {
                    Text("Sent").font(.caption2).foregroundStyle(.secondary)
                }
                if note.resolved {
                    Text("Resolved").font(.caption2).foregroundStyle(.secondary)
                }
                Spacer()
                Button(note.resolved ? "Reopen" : "Resolve") {
                    Task { await model.togglePlanNoteResolved(note) }
                }
                .buttonStyle(.borderless)
                .font(.caption)
                Button("Reply") {
                    replyingTo = replyingTo == note.id ? nil : note.id
                    replyBody = ""
                }
                .buttonStyle(.borderless)
                .font(.caption)
                Button("Delete") {
                    Task { await model.deletePlanNote(note.id) }
                }
                .buttonStyle(.borderless)
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            if !note.body.isEmpty {
                MarkdownView(note.body)
                    .opacity(note.resolved ? 0.65 : 1)
            }

            // Suggested replacement or deletion diff preview (Plannotator-style).
            if let suggestion = note.suggestion {
                VStack(alignment: .leading, spacing: 4) {
                    if let quote = note.quote, !quote.isEmpty {
                        Text(verbatim: "− \(quote)")
                            .font(.callout.monospaced())
                            .strikethrough(suggestion.isEmpty)
                            .foregroundStyle(RedPenTheme.diffDelText)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color(nsColor: RedPenTheme.nsDiffDelBg), in: RoundedRectangle(cornerRadius: 4))
                    }
                    if !suggestion.isEmpty {
                        Text(verbatim: "+ \(suggestion)")
                            .font(.callout.monospaced())
                            .foregroundStyle(RedPenTheme.diffAddText)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color(nsColor: RedPenTheme.nsDiffAddBg), in: RoundedRectangle(cornerRadius: 4))
                    }
                }
            }

            // Agent multiple-choice question pills (Dottie-style).
            if !note.options.isEmpty {
                WrapLayout(spacing: 6) {
                    ForEach(note.options, id: \.self) { option in
                        let selected = note.selectedOptions.contains(option)
                        Button {
                            var next = note.selectedOptions
                            if note.multiSelect {
                                if selected { next.removeAll { $0 == option } } else { next.append(option) }
                            } else {
                                next = selected ? [] : [option]
                            }
                            Task { await model.answerPlanOptions(noteId: note.id, selected: next) }
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: selected ? "checkmark" : "circle")
                                    .font(.system(size: 10, weight: .bold))
                                Text(option)
                            }
                            .font(.callout.weight(selected ? .semibold : .regular))
                            .foregroundStyle(selected ? Color.white : Color.primary)
                            .padding(.horizontal, 11)
                            .padding(.vertical, 4.5)
                            .background(selected ? RedPenTheme.vermilion : RedPenTheme.canvasBg, in: Capsule())
                            .overlay(Capsule().strokeBorder(selected ? RedPenTheme.vermilion : RedPenTheme.hairline, lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }

            if !replies.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(replies, id: \.id) { reply in
                        HStack(alignment: .top, spacing: 6) {
                            Text("↳").foregroundStyle(.secondary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(reply.by).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                MarkdownView(reply.body)
                            }
                        }
                    }
                }
                .padding(.leading, 10)
            }

            if replyingTo == note.id {
                HStack(spacing: 8) {
                    TextField("Reply", text: $replyBody, prompt: Text("Write a reply…"))
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { submitReply(to: note.id) }
                    Button("Send") { submitReply(to: note.id) }
                        .buttonStyle(.borderedProminent)
                        .disabled(replyBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .padding(12)
        .background(accent.opacity(note.resolved ? 0.03 : 0.06), in: RoundedRectangle(cornerRadius: 8))
        .overlay(alignment: .leading) {
            RoundedRectangle(cornerRadius: 2).fill(accent).frame(width: 3)
        }
    }

    private func submitReply(to noteId: Int64) {
        let body = replyBody.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else { return }
        replyBody = ""
        replyingTo = nil
        Task { await model.addPlanNote(quote: nil, line: nil, ink: .note, body: body, replyTo: noteId) }
    }
}

/// Sheet for sending a Plan Review round (Approve / Needs Changes / Has Comments) to a listening agent.
struct PlanRoundSheet: View {
    @Bindable var model: AppModel
    @Bindable var live: LiveState
    @State private var draft: Result<PlanRoundDraft, Error>?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Send Plan Review on \(live.activePlan?.title ?? "Plan")").font(.headline)
                Text("Delivered live to an agent calling `wait_for_plan_review` or `redpen plan --wait`.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Picker("Verdict", selection: $live.roundVerdict) {
                Text("Approve").tag(ReviewVerdict.approve)
                Text("Needs Changes").tag(ReviewVerdict.requestChanges)
                Text("Has Comments").tag(ReviewVerdict.comment)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .disabled(live.roundSent)
            TextField("Summary", text: $live.roundSummary, prompt: Text("Overall feedback or guidance, in Markdown"), axis: .vertical)
                .lineLimit(3...6)
                .textFieldStyle(.roundedBorder)
                .disabled(live.roundSent)
            VStack(alignment: .leading, spacing: 6) {
                Text("What the agent reads").font(.subheadline).foregroundStyle(.secondary)
                ScrollView {
                    Text(previewText)
                        .font(.callout.monospaced())
                        .foregroundStyle(isRefused ? .tertiary : .primary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8)
                }
                .frame(height: 160)
                .background(Color(nsColor: .textBackgroundColor), in: .rect(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
            }
            if let said = live.roundSaid {
                Text(verbatim: said)
                    .font(.callout)
                    .foregroundStyle(live.roundSent ? Color.secondary : Color.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if !live.roundSent, case .success(let d) = draft {
                    Text(d.noteCount == 1 ? "1 note" : "\(d.noteCount) notes")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                if live.roundSent {
                    Button("Done") { dismiss() }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("Cancel", role: .cancel) { dismiss() }
                        .keyboardShortcut(.cancelAction)
                    Button("Copy as Prompt") {
                        Task { await model.copyPlanRound(summary: live.roundSummary, verdict: live.roundVerdict) }
                    }
                    .disabled(isRefused)
                    Button(live.roundSending ? "Sending…" : (live.roundVerdict == .approve ? "Approve Plan" : "Send Round")) {
                        Task { await model.sendPlanRound(summary: live.roundSummary, verdict: live.roundVerdict) }
                    }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(live.roundSending || isRefused)
                }
            }
        }
        .padding(20)
        .frame(width: 560)
        .task(id: PlanRoundAsk(summary: live.roundSummary, verdict: live.roundVerdict)) {
            draft = await model.planRoundDraft(summary: live.roundSummary, verdict: live.roundVerdict)
        }
    }

    private var previewText: String {
        switch draft {
        case .success(let d): d.text
        case .failure(let e): said(e)
        case nil: ""
        }
    }

    private var isRefused: Bool {
        if case .failure = draft { true } else { false }
    }
}

private struct PlanRoundAsk: Hashable {
    let summary: String
    let verdict: ReviewVerdict
}

/// Read-only, natively selectable Markdown block backed by `NSTextView` so the user can drag-highlight any phrase in a
/// plan to comment, suggest a replacement, or delete it.
struct SelectablePlanBlock: NSViewRepresentable {
    let markdown: String
    let onSelect: (String, CGRect) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onSelect: onSelect) }

    func makeNSView(context: Context) -> PlanBlockTextView {
        let view = PlanBlockTextView()
        view.isEditable = false
        view.isSelectable = true
        view.drawsBackground = false
        view.selectedTextAttributes = [
            .backgroundColor: RedPenTheme.nsHighlightBg,
            .foregroundColor: NSColor.labelColor,
        ]
        view.textContainerInset = .zero
        view.textContainer?.lineFragmentPadding = 0
        view.textContainer?.widthTracksTextView = true
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.delegate = context.coordinator
        view.apply(markdown: markdown)
        return view
    }

    func updateNSView(_ view: PlanBlockTextView, context: Context) {
        context.coordinator.onSelect = onSelect
        if view.sourceMarkdown != markdown {
            view.apply(markdown: markdown)
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: PlanBlockTextView, context: Context) -> CGSize? {
        let width = max(proposal.width ?? 720, 80)
        // Measure without mutating nsView.frame so SwiftUI never re-enters layout in a loop.
        let rect = nsView.rendered.boundingRect(
            with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading]
        )
        return CGSize(width: width, height: max(ceil(rect.height) + 4, 20))
    }

    @MainActor final class Coordinator: NSObject, NSTextViewDelegate {
        var onSelect: (String, CGRect) -> Void
        init(onSelect: @escaping (String, CGRect) -> Void) { self.onSelect = onSelect }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let tv = notification.object as? NSTextView else { return }
            let range = tv.selectedRange()
            guard range.length > 0 else {
                onSelect("", .zero)
                return
            }
            let text = (tv.string as NSString).substring(with: range).trimmingCharacters(in: .whitespacesAndNewlines)
            var rect = CGRect.zero
            if let lm = tv.layoutManager, let tc = tv.textContainer {
                let glyphRange = lm.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
                rect = lm.boundingRect(forGlyphRange: glyphRange, in: tc)
            }
            onSelect(text, rect)
        }
    }
}

final class PlanBlockTextView: NSTextView {
    var sourceMarkdown = ""
    var rendered = NSAttributedString()

    func apply(markdown: String) {
        sourceMarkdown = markdown
        let attr = Self.render(markdown)
        rendered = attr
        textStorage?.setAttributedString(attr)
    }

    private static func render(_ markdown: String) -> NSAttributedString {
        let trimmed = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        // Fenced code block
        if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
            var lines = trimmed.components(separatedBy: "\n")
            if !lines.isEmpty { lines.removeFirst() }
            if let last = lines.last, last.trimmingCharacters(in: .whitespaces).hasPrefix("```")
                || last.trimmingCharacters(in: .whitespaces).hasPrefix("~~~") {
                lines.removeLast()
            }
            let code = lines.joined(separator: "\n")
            return NSAttributedString(string: code, attributes: [
                .font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .regular),
                .foregroundColor: NSColor.labelColor,
            ])
        }
        // Headings
        if trimmed.hasPrefix("#") {
            let hashes = trimmed.prefix(while: { $0 == "#" }).count
            let title = String(trimmed.dropFirst(hashes)).trimmingCharacters(in: .whitespaces)
            let size: CGFloat = switch hashes {
            case 1: 20
            case 2: 16
            default: 14
            }
            return NSAttributedString(string: title, attributes: [
                .font: NSFont.systemFont(ofSize: size, weight: .semibold),
                .foregroundColor: NSColor.labelColor,
            ])
        }
        // Paragraphs and lists with inline Markdown formatting
        let baseFont = NSFont.systemFont(ofSize: 13.5)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        if let attr = try? AttributedString(
            markdown: trimmed,
            options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            let ns = NSMutableAttributedString(attr)
            let full = NSRange(location: 0, length: ns.length)
            ns.addAttribute(.foregroundColor, value: NSColor.labelColor, range: full)
            ns.addAttribute(.paragraphStyle, value: style, range: full)
            ns.enumerateAttribute(.font, in: full) { value, range, _ in
                if value == nil {
                    ns.addAttribute(.font, value: baseFont, range: range)
                }
            }
            return ns
        }
        return NSAttributedString(string: trimmed, attributes: [
            .font: baseFont,
            .foregroundColor: NSColor.labelColor,
            .paragraphStyle: style,
        ])
    }
}
