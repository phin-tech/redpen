import AppKit
import SwiftUI

/// Review a Pull Request… (⇧⌘O): a pull request that asks nothing of you, picked by `owner/name#12` or its address,
/// and listed under Picked, closed or merged too, until you stop reviewing it. The engine's half is `ffi/src/picks.rs`.
struct PickState {
    /// Whether the sheet asking which one is up.
    var asking = false
    /// The sheet's words, kept here rather than in the sheet so a driven run can fill them.
    var text = ""
    var busy = false
    /// Why it couldn't be picked, in the sheet.
    var problem: String?
    /// The key of the last one picked, for the log and the driver.
    var picked: String?
}

/// Where a copied pull request's address is looked for. A driven run reads a pasteboard of its own, so it neither reads
/// nor changes what Sam copied.
@MainActor
enum PickPasteboard {
    static var board: NSPasteboard {
        Driver.isDriving ? NSPasteboard(name: NSPasteboard.Name("tech.phin.redpen-native.driver")) : .general
    }
}

extension AppModel {
    /// Opens the sheet, filled in with a pull request's address if one was copied, since that's where one from a
    /// browser or a chat is.
    func askPick() {
        var asking = PickState(asking: true)
        if let copied = PickPasteboard.board.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines),
           namesPull(text: copied) {
            asking.text = copied
        }
        picks = asking
    }

    func cancelPick() {
        picks.asking = false
        picks.problem = nil
    }

    /// Picks what the sheet says, asking its Forge for it; the sheet stays to say why if it couldn't be picked. A
    /// driven run never asks a Forge, so it's refused here, as Forge actions are; `pick-made-up` stands in.
    func sendPick() async {
        let text = picks.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let engine, !picks.busy, !text.isEmpty else { return }
        picks.problem = nil
        if Driver.refusesForge {
            picks.problem = "A driven run never asks a Forge, so \(text) wasn’t fetched."
            log("refused picking \(text)")
            return
        }
        picks.busy = true
        defer { picks.busy = false }
        do {
            let key = try await engine.pick(text)
            picks.asking = false
            await show(picked: key)
        } catch {
            picks.problem = said(error)
        }
    }

    /// Picks `text` as `state`, made up as `title` rather than fetched, as a driven run feeds one.
    func pickMadeUp(_ text: String, title: String, state: PullState) async {
        guard let engine else { return }
        do {
            await show(picked: try await engine.pickMadeUp(text, title, state))
        } catch {
            picks.problem = said(error)
        }
    }

    /// Lists and selects the pull request just picked, in Picked if that's where it's listed.
    private func show(picked key: String) async {
        picks.picked = key
        log("picked \(key)")
        await reload()
        let kind = sections.first { $0.pulls.contains { $0.key == key } }?.kind
        destination = .place(kind == .picked ? .picked : .everything)
        selectedPull = key
    }

    /// Stops reviewing a picked pull request, which leaves Picked.
    func stopReviewing(_ pull: PullRow) async {
        guard let engine else { return }
        do {
            try await engine.unpick(pull.key)
        } catch {
            self.error = said(error)
            return
        }
        await reload()
        if selectedPull == pull.key && self.pull == nil { selectedPull = nil }
    }
}

extension Engine {
    /// A read from the Forge, as you. Only `AppModel.sendPick` calls it, and never in a driven run that isn't live.
    @concurrent fileprivate func pick(_ text: String) async throws -> String {
        try core.pickPull(text: text)
    }

    @concurrent fileprivate func pickMadeUp(_ text: String, _ title: String, _ state: PullState) async throws -> String {
        try core.pickMadeUp(text: text, title: title, state: state)
    }

    @concurrent fileprivate func unpick(_ key: String) async throws {
        try core.unpickPull(key: key)
    }
}

/// The sheet asking which pull request to review. Return picks, Escape cancels.
struct PickSheet: View {
    @Bindable var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Review a Pull Request").font(.headline)
            TextField("Pull request", text: $model.picks.text, prompt: Text("owner/name#12, or its address"))
                .textFieldStyle(.roundedBorder)
                .labelsHidden()
                .onSubmit { Task { await model.sendPick() } }
            Text("One that hasn’t asked you. It’s listed under Picked, closed or merged too, until you stop reviewing it.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let problem = model.picks.problem {
                Text(problem).font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if model.picks.busy { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel", role: .cancel) { model.cancelPick() }
                    .keyboardShortcut(.cancelAction)
                Button(model.picks.busy ? "Fetching…" : "Review") { Task { await model.sendPick() } }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.picks.busy
                        || model.picks.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 460)
    }
}

/// A closed or merged pull request's state, as a row's mark or beside the pull request's heading; nothing while open.
struct PullStateMark: View {
    let state: PullState
    /// Words beside the picture, for the heading.
    var words = false

    var body: some View {
        switch state {
        case .open:
            EmptyView()
        case .closed:
            mark("Closed", "xmark.circle.fill", .red)
        case .merged:
            mark("Merged", "arrow.triangle.merge", .purple)
        }
    }

    @ViewBuilder private func mark(_ title: String, _ symbol: String, _ color: Color) -> some View {
        if words {
            Label(title, systemImage: symbol)
                .font(.callout.weight(.medium))
                .foregroundStyle(color)
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background(color.opacity(0.12), in: .capsule)
        } else {
            Image(systemName: symbol).foregroundStyle(color).help(title)
        }
    }
}

extension View {
    /// The sheet asking which pull request to review, over the window.
    func pickSheet(_ model: AppModel) -> some View {
        modifier(PickPresenter(model: model))
    }
}

private struct PickPresenter: ViewModifier {
    @Bindable var model: AppModel

    func body(content: Content) -> some View {
        content.sheet(isPresented: Binding(get: { model.picks.asking }, set: { if !$0 { model.cancelPick() } })) {
            PickSheet(model: model)
        }
    }
}
