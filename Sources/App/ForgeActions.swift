import SwiftUI

/// An action on the Forge that asks for words first, in a sheet.
/// Its raw value is the driver's name for it.
enum ForgeAsk: String, CaseIterable {
    case comment, approve, close, reviewers
    case requestChanges = "request-changes", addLabels = "add-labels", removeLabels = "remove-labels"

    func title(_ pull: PullRow) -> String {
        let name = "\(pull.repo)#\(pull.number)"
        return switch self {
        case .comment: "Comment on \(name)"
        case .approve: "Approve \(name)"
        case .requestChanges: "Request Changes to \(name)"
        case .close: "Close \(name)"
        case .reviewers: "Request Reviews of \(name)"
        case .addLabels: "Label \(name)"
        case .removeLabels: "Remove Labels from \(name)"
        }
    }

    /// What's asked for, which is the field's placeholder.
    var prompt: String {
        switch self {
        case .comment: "Your comment, in Markdown"
        case .approve: "A word with it (optional)"
        case .requestChanges: "What should change"
        case .close: "Why, for the author (optional)"
        case .reviewers: "Logins, and teams as org/team, with spaces or commas between"
        case .addLabels, .removeLabels: "Labels, with commas between"
        }
    }

    var button: String {
        switch self {
        case .comment: "Comment"
        case .approve: "Approve"
        case .requestChanges: "Request Changes"
        case .close: "Close Pull Request"
        case .reviewers: "Request"
        case .addLabels: "Add"
        case .removeLabels: "Remove"
        }
    }

    /// Whether the words can run to paragraphs, rather than being a list of names.
    var isProse: Bool { [.comment, .approve, .requestChanges, .close].contains(self) }

    /// Whether it can't go without words. The engine says so too; this only dims the button.
    var needsWords: Bool { ![.approve, .close].contains(self) }

    func action(_ text: String) -> ForgeAction {
        switch self {
        case .comment: .comment(body: text)
        case .approve: .approve(body: text)
        case .requestChanges: .requestChanges(body: text)
        case .close: .close(note: text)
        case .reviewers: .requestReviewers(typed: text)
        case .addLabels: .addLabels(typed: text)
        case .removeLabels: .removeLabels(typed: text)
        }
    }
}

/// A merge, which is confirmed before it's asked for, since it can't be taken back.
enum ForgeMerge: String, CaseIterable {
    case squash, merge, rebase
    case whenReady = "when-ready"

    var menuTitle: String {
        switch self {
        case .squash: "Squash and Merge…"
        case .merge: "Merge…"
        case .rebase: "Rebase and Merge…"
        case .whenReady: "Squash and Merge When Ready…"
        }
    }

    func title(_ pull: PullRow) -> String {
        let name = "\(pull.repo)#\(pull.number)"
        return switch self {
        case .squash: "Squash and Merge \(name)?"
        case .merge: "Merge \(name)?"
        case .rebase: "Rebase and Merge \(name)?"
        case .whenReady: "Squash and Merge \(name) When It’s Ready?"
        }
    }

    func message(_ pull: PullRow) -> String {
        switch self {
        case .whenReady: "The Forge merges it once its checks pass and it has the approvals it needs."
        default: "“\(pull.title)” is merged into \(pull.base) at the commit Red Pen last saw."
        }
    }

    var button: String {
        switch self {
        case .squash: "Squash and Merge"
        case .merge: "Merge"
        case .rebase: "Rebase and Merge"
        case .whenReady: "Merge When Ready"
        }
    }

    var action: ForgeAction {
        switch self {
        case .squash: .merge(way: .squash)
        case .merge: .merge(way: .merge)
        case .rebase: .merge(way: .rebase)
        case .whenReady: .mergeWhenReady(way: .squash)
        }
    }
}

/// What the window shows of an action on the Forge: the sheet or confirmation asking for it, and how it went.
struct ForgeActing {
    /// The pull request it's for, taken when it was asked for, so moving the selection meanwhile can't change it.
    var pull: PullRow?
    var asking: ForgeAsk?
    var confirming: ForgeMerge?
    /// The sheet's words, kept here rather than in the sheet so a driven run can fill them.
    var text = ""
    var busy = false
    /// Why it wasn't done, or what went wrong after: in the sheet while it's up, else in an alert.
    var problem: String?
    /// What was done last, for the log and the driver.
    var done: String?
}

extension AppModel {
    /// Opens the sheet asking for what `ask` needs, for `pull`.
    func ask(_ ask: ForgeAsk, about pull: PullRow) {
        forge = ForgeActing(pull: pull, asking: ask)
    }

    /// Asks to confirm `merge` of `pull`.
    func confirm(_ merge: ForgeMerge, of pull: PullRow) {
        forge = ForgeActing(pull: pull, confirming: merge)
    }

    /// Sends what the sheet asked for; the sheet closes once it's done, and stays to say why if it wasn't.
    func sendAsked() async {
        guard let ask = forge.asking, let pull = forge.pull else { return }
        if await onForge(ask.action(forge.text), pull) { forge.asking = nil }
    }

    func sendConfirmed() async {
        guard let merge = forge.confirming, let pull = forge.pull else { return }
        forge.confirming = nil
        await onForge(merge.action, pull)
    }

    /// Does an action that asks for nothing.
    func act(_ action: ForgeAction, on pull: PullRow) async {
        forge = ForgeActing(pull: pull)
        await onForge(action, pull)
    }

    func cancelForge() {
        forge.asking = nil
        forge.confirming = nil
        forge.problem = nil
    }

    /// Every write to a Forge goes through here: a driven run is refused before the engine's asked, as it must never
    /// post as you. Once it's done the pull request is fetched again, and a refresh that fails says so without
    /// making the action look undone, which it isn't.
    @discardableResult
    private func onForge(_ action: ForgeAction, _ pull: PullRow) async -> Bool {
        guard let engine, !forge.busy else { return false }
        forge.problem = nil
        if Driver.refusesWrite(to: pull.repo) {
            forge.problem = "A driven run never acts on a Forge, so \(pull.repo)#\(pull.number) was left as it was."
            log("refused on the Forge: \(action)")
            return false
        }
        forge.busy = true
        defer { forge.busy = false }
        let done: String
        do {
            done = try await engine.act(pull.key, action)
        } catch {
            forge.problem = said(error)
            return false
        }
        forge.done = done
        log(done)
        do {
            log(try await engine.refreshPull(pull.key))
        } catch {
            forge.asking = nil
            forge.problem = "\(done) It couldn’t be fetched again: \(said(error))"
        }
        await reload()
        return true
    }
}

extension Engine {
    /// A write to the Forge, as you. Only `AppModel.onForge` calls it, and never in a driven run.
    @concurrent fileprivate func act(_ key: String, _ action: ForgeAction) async throws -> String {
        try core.act(key: key, action: action)
    }

    /// A read from the Forge. Only `AppModel.onForge` calls it, after an action, and so never in a driven run.
    @concurrent fileprivate func refreshPull(_ key: String) async throws -> String {
        try core.refreshPull(key: key)
    }
}

/// The sheet asking for an action's words.
struct ForgeSheet: View {
    @Bindable var model: AppModel
    let ask: ForgeAsk
    let pull: PullRow

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(ask.title(pull)).font(.headline)
            if ask.isProse {
                TextField(ask.button, text: $model.forge.text, prompt: Text(ask.prompt), axis: .vertical)
                    .lineLimit(5...10)
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
            } else {
                TextField(ask.button, text: $model.forge.text, prompt: Text(ask.prompt))
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
                    .onSubmit { Task { await model.sendAsked() } }
            }
            if [.addLabels, .removeLabels].contains(ask) {
                let labels = pull.labels.map(\.name)
                Text(labels.isEmpty ? "It has no labels." : "On it: \(labels.joined(separator: ", "))")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if let problem = model.forge.problem {
                Text(problem).font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { model.cancelForge() }
                    .keyboardShortcut(.cancelAction)
                Button(model.forge.busy ? "Sending…" : ask.button) { Task { await model.sendAsked() } }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.forge.busy
                        || (ask.needsWords && model.forge.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }
        .padding(20)
        .frame(width: 460)
    }
}

extension View {
    /// The sheets, confirmations and alerts of actions on the Forge, over the window.
    func forgeActions(_ model: AppModel) -> some View {
        modifier(ForgePresenter(model: model))
    }
}

private struct ForgePresenter: ViewModifier {
    @Bindable var model: AppModel

    func body(content: Content) -> some View {
        let pull = model.forge.pull
        content
            .sheet(isPresented: Binding(
                get: { model.forge.asking != nil }, set: { if !$0 { model.cancelForge() } })
            ) {
                if let ask = model.forge.asking, let pull {
                    ForgeSheet(model: model, ask: ask, pull: pull)
                }
            }
            .confirmationDialog(
                pull.flatMap { model.forge.confirming?.title($0) } ?? "",
                isPresented: Binding(
                    get: { model.forge.confirming != nil }, set: { if !$0 { model.forge.confirming = nil } }),
                titleVisibility: .visible
            ) {
                Button(model.forge.confirming?.button ?? "Merge") { Task { await model.sendConfirmed() } }
                    .keyboardShortcut(.defaultAction)
                Button("Cancel", role: .cancel) { model.cancelForge() }
            } message: {
                Text(pull.flatMap { model.forge.confirming?.message($0) } ?? "")
            }
            // With no sheet up, what went wrong is said over the window.
            .alert("Couldn’t Do That on the Forge", isPresented: Binding(
                get: { model.forge.problem != nil && model.forge.asking == nil && model.forge.confirming == nil },
                set: { if !$0 { model.forge.problem = nil } })
            ) {
                Button("OK") {}
            } message: {
                Text(model.forge.problem ?? "")
            }
    }
}
