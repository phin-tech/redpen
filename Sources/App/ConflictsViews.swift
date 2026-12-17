import SwiftUI

/// The conflicts, in the middle column in place of Local Changes' files: each file's, with what's chosen for each.
struct ConflictList: View {
    @Bindable var model: AppModel

    var body: some View {
        let conflicts = model.conflicts
        if let view = conflicts.view {
            List(selection: Bindable(conflicts).focused) {
                ForEach(view.files, id: \.path) { file in
                    Section {
                        ForEach(rows(of: file), id: \.id) { item in
                            ConflictRow(item: item, view: view, conflicts: conflicts).tag(item.id)
                        }
                    } header: {
                        Text(file.path).help(file.summary(view))
                    }
                }
            }
            .listStyle(.inset)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                ConflictsCount(decided: conflicts.decided, of: conflicts.items.count)
            }
            .navigationTitle(view.heading)
            .navigationSubtitle(view.branch)
        }
    }

    private func rows(of file: ConflictFileView) -> [ConflictItem] {
        file.kind == .content ? file.hunks.map { ConflictItem(file: file, hunk: $0) } : [ConflictItem(file: file, hunk: nil)]
    }
}

private struct ConflictRow: View {
    let item: ConflictItem
    let view: ConflictsView
    let conflicts: ConflictsModel

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: conflicts.isDecided(item) ? "checkmark.circle.fill" : "circle")
                .foregroundStyle(conflicts.isDecided(item) ? Color.green : Color.secondary)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).lineLimit(1)
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer()
            if !conflicts.isDecided(item), conflicts.proposal(for: item) != nil {
                Image(systemName: "sparkles").foregroundStyle(.purple).help("The agent proposes a resolution")
            }
        }
        .font(.callout)
    }

    private var title: String {
        guard let hunk = item.hunk else { return item.file.summary(view) }
        return "Conflict \(hunk.index + 1) · line \(hunk.startLine)"
    }

    private var detail: String {
        if let hunk = item.hunk {
            if let choice = conflicts.choices[hunk.fingerprint] { return "Chosen: \(choice.pick.title)" }
        } else if let pick = conflicts.wholeFiles[item.file.path] {
            return "Chosen: \(pick.title)"
        }
        return conflicts.proposal(for: item) != nil ? "The agent proposes a resolution" : "Nothing chosen yet"
    }
}

private struct ConflictsCount: View {
    let decided: Int
    let of: Int

    var body: some View {
        HStack(spacing: 8) {
            ProgressView(value: Double(decided), total: Double(max(of, 1)))
                .progressViewStyle(.linear)
                .frame(maxWidth: 72)
            Text("\(decided) of \(of) chosen")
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

/// The conflict chosen in the list: its two sides, what's chosen, and the agent's proposal, under a bar saying what's
/// stopped and going on with it.
struct ConflictsPane: View {
    @Bindable var model: AppModel

    var body: some View {
        let conflicts = model.conflicts
        VStack(spacing: 0) {
            if let view = conflicts.view {
                ConflictsBar(model: model, view: view)
                Divider()
                if conflicts.items.isEmpty {
                    ContentUnavailableView(
                        "Everything’s Staged", systemImage: "checkmark.circle",
                        description: Text("Nothing’s left in conflict. \(view.continueTitle) to go on."))
                }
                ScrollView {
                    if let item = conflicts.current {
                        ConflictPage(model: model, view: view, item: item)
                            .padding(20)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .sheet(item: Bindable(conflicts).editing) { edit in ConflictEditor(model: model, edit: edit) }
        .confirmationDialog(abortTitle, isPresented: Bindable(conflicts).confirmingAbort) {
            Button(abortTitle, role: .destructive) { Task { await model.abortConflicts() } }
        } message: {
            Text("The clone goes back to how it was before it began, and what’s been chosen here is lost.")
        }
        .task(id: conflicts.folder) {
            // The agent's proposals are written by another process; this is how they arrive.
            while !Task.isCancelled, let folder = conflicts.folder {
                try? await Task.sleep(for: .seconds(3))
                if !conflicts.running { await model.readConflicts(folder) }
            }
        }
    }

    private var abortTitle: String {
        AppCommands.command("conflicts.abort")?.title(in: CommandContext(model: model)).replacingOccurrences(
            of: "…", with: "") ?? "Abort"
    }
}

/// What's stopped, its sides, and the buttons that go on with it.
private struct ConflictsBar: View {
    let model: AppModel
    let view: ConflictsView

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Text(view.heading)
                    .font(.callout.weight(.semibold))
                    .padding(.horizontal, 8).padding(.vertical, 2)
                    .background(Color.orange.opacity(0.18), in: .capsule)
                    .foregroundStyle(.orange)
                    .fixedSize()
                Spacer(minLength: 0)
                // The buttons keep their words; the lines under them give way in a narrow window.
                Group {
                    CommandButton(id: "conflicts.copy-prompt", model: model, title: "Ask the Agent", symbol: "sparkles")
                        .help("Copy a prompt asking an agent to propose a resolution for each conflict")
                    if view.canSkip { CommandButton(id: "conflicts.skip", model: model, symbol: "forward") }
                    if view.canAbort { CommandButton(id: "conflicts.abort", model: model, symbol: "xmark") }
                    continueButton
                }
                .fixedSize()
            }
            Text("Current: \(side(view.currentTitle, view.currentDetail)) · Incoming: \(side(view.incomingTitle, view.incomingDetail))")
                .font(.callout)
                .lineLimit(1)
                .truncationMode(.middle)
            if let stopped = view.stopped {
                Text("Applying \(stopped)").font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            if let said = model.conflicts.said {
                Text(said).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
    }

    private var continueButton: some View {
        let context = CommandContext(model: model)
        let command = AppCommands.command("conflicts.continue")
        return Button(command?.title(in: context) ?? "Continue") { command?.perform(in: context) }
            .buttonStyle(.borderedProminent)
            .disabled(command?.available(in: context) != true)
            .help("Write and stage what’s chosen, and go on (⌥⌘Return)")
    }

    private func side(_ title: String, _ detail: String?) -> String {
        detail.map { "\(title) (\($0))" } ?? title
    }
}

/// One conflict, or one file kept or deleted whole.
private struct ConflictPage: View {
    let model: AppModel
    let view: ConflictsView
    let item: ConflictItem

    var body: some View {
        let conflicts = model.conflicts
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 2) {
                Text(item.file.path).font(.title3.weight(.semibold))
                Text(subtitle).font(.callout).foregroundStyle(.secondary)
            }
            if let proposal = conflicts.proposal(for: item) {
                ProposalCard(model: model, proposal: proposal)
            }
            if let hunk = item.hunk {
                let chosen = conflicts.choices[hunk.fingerprint]
                HStack(alignment: .top, spacing: 12) {
                    SideColumn(title: "Current", side: view.currentTitle, text: hunk.current,
                               chosen: chosen?.pick == .current || chosen?.pick == .both,
                               command: "conflicts.accept-current", model: model)
                    SideColumn(title: "Incoming", side: view.incomingTitle, text: hunk.incoming,
                               chosen: chosen?.pick == .incoming || chosen?.pick == .both,
                               command: "conflicts.accept-incoming", model: model)
                }
                HStack {
                    CommandButton(id: "conflicts.accept-both", model: model, symbol: "square.on.square")
                    CommandButton(id: "conflicts.edit", model: model, symbol: "pencil")
                    Spacer()
                    if chosen != nil {
                        CommandButton(id: "conflicts.clear", model: model, symbol: "arrow.uturn.backward")
                    }
                }
                if let base = hunk.base {
                    DisclosureGroup("Before either: the common ancestor") {
                        CodeBlock(text: base).padding(.top, 4)
                    }
                    .font(.callout)
                }
                if let chosen {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Chosen: \(chosen.pick.title)").font(.subheadline).foregroundStyle(.secondary)
                        CodeBlock(text: lines(of: chosen, hunk))
                    }
                }
            } else {
                Text(item.file.summary(view)).font(.callout)
                HStack {
                    ForEach(item.file.wholePicks, id: \.self) { pick in
                        Button(pick.title) { model.choose(whole: pick) }
                            .buttonStyle(.bordered)
                            .tint(conflicts.wholeFiles[item.file.path] == pick ? .accentColor : nil)
                    }
                    Spacer()
                    if conflicts.wholeFiles[item.file.path] != nil {
                        CommandButton(id: "conflicts.clear", model: model, symbol: "arrow.uturn.backward")
                    }
                }
                if item.file.kind == .malformed {
                    Text("Mend the markers in the file by hand, then read the Local Changes again.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
            HStack {
                Spacer()
                CommandButton(id: "conflicts.stage-file", model: model, symbol: "tray.and.arrow.down")
                    .help("Write this file as chosen and stage it (⌘S)")
            }
        }
    }

    private var subtitle: String {
        guard let hunk = item.hunk else { return "The whole file" }
        let of = item.file.hunks.count
        return "Conflict \(hunk.index + 1) of \(of), lines \(hunk.startLine)–\(max(hunk.startLine, hunk.endLine - 1))"
    }

    private func lines(of choice: HunkChoice, _ hunk: ConflictHunkView) -> String {
        switch choice.pick {
        case .current: hunk.current
        case .incoming: hunk.incoming
        case .both: hunk.current + hunk.incoming
        case .custom: choice.text ?? ""
        }
    }
}

/// One side of a conflict, with the button that keeps it.
private struct SideColumn: View {
    let title: String
    let side: String
    let text: String
    let chosen: Bool
    let command: String
    let model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 4) {
                Text(title).font(.subheadline.weight(.semibold))
                Text(side).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                if chosen { Image(systemName: "checkmark.circle.fill").foregroundStyle(.green) }
            }
            CodeBlock(text: text)
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(chosen ? Color.accentColor : .clear, lineWidth: 2))
            CommandButton(id: command, model: model, title: "Keep \(title)",
                          symbol: command.hasSuffix("current") ? "arrow.left" : "arrow.right")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Lines of code as they are, or a word saying there are none.
private struct CodeBlock: View {
    let text: String

    var body: some View {
        Group {
            if text.isEmpty {
                Text("No lines").italic().foregroundStyle(.secondary)
            } else {
                Text(verbatim: text.hasSuffix("\n") ? String(text.dropLast()) : text)
                    .textSelection(.enabled)
            }
        }
        .font(.callout.monospaced())
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
        .background(Color(nsColor: .textBackgroundColor), in: .rect(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
    }
}

/// The agent's proposal for a conflict, with why, and Apply and Dismiss.
private struct ProposalCard: View {
    let model: AppModel
    let proposal: ConflictProposalView

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "sparkles").foregroundStyle(.purple)
                Text("\(proposal.by) proposes to \(proposal.pick.title)").font(.callout.weight(.semibold))
                Spacer()
                CommandButton(id: "conflicts.dismiss-proposal", model: model, title: "Dismiss", symbol: "xmark")
                CommandButton(id: "conflicts.apply-proposal", model: model, title: "Apply", symbol: "checkmark")
                    .buttonStyle(.borderedProminent)
            }
            Text(proposal.rationale).font(.callout).fixedSize(horizontal: false, vertical: true)
            if let code = proposal.code {
                CodeBlock(text: code)
            }
        }
        .padding(12)
        .background(Color.purple.opacity(0.08), in: .rect(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.purple.opacity(0.3)))
    }
}

/// Lines of your own for a conflict, begun from what's chosen or both sides.
private struct ConflictEditor: View {
    let model: AppModel
    @State var edit: ConflictEdit
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("The Lines for \(edit.path)").font(.headline)
            TextEditor(text: $edit.text)
                .font(.callout.monospaced())
                .frame(minHeight: 220)
                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.separator))
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Use These Lines") {
                    model.useLines(edit)
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 560)
    }
}
