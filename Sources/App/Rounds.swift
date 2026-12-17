import AppKit
import SwiftUI

/// Rounds: feedback on Local Changes for the agent writing them, kept for `redpen poll` in the clone to hand over, as
/// the GPUI app sends it (`docs/adr/0002-…`). ⌘Return in Local Changes opens it, as it opens a review of a
/// pull request.
@MainActor @Observable
final class RoundState {
    var composing = false
    /// What's being written, kept here rather than in the sheet so it's there again if the sheet's closed unsent.
    var summary = ""
    var verdict = ReviewVerdict.comment
    var sending = false
    /// What the last send or copy came to, said in the sheet.
    var said: String?
    /// Set once the round has gone, so the sheet says so and offers only Done.
    var sent = false
}

extension ReviewVerdict {
    /// What a round says of the changes, in the words the agent reads.
    var roundTitle: String {
        switch self {
        case .comment: "Has Comments"
        case .requestChanges: "Needs Changes"
        case .approve: "Looks Good"
        }
    }

    static var roundOrder: [ReviewVerdict] { [.comment, .requestChanges, .approve] }
}

extension AppModel {
    /// Whether the open Local Changes are shown, so a round can be sent on them.
    var showsLocalChanges: Bool {
        if case .local(let folder) = destination { return changes?.folder == folder }
        return false
    }

    func openRound() {
        guard showsLocalChanges else { return }
        // A round that went is done with; one closed unsent is still being written.
        if rounds.sent {
            rounds.summary = ""
            rounds.verdict = .comment
        }
        rounds.said = nil
        rounds.sent = false
        rounds.composing = true
    }

    func roundDraft(summary: String, verdict: ReviewVerdict) async -> Result<RoundDraft, Error>? {
        guard let engine, let subject = changes?.subject, let folder = subject.folder else { return nil }
        do {
            return .success(try await engine.roundDraft(folder, subject: subject.key, patch: subject.patch, summary: summary, verdict: verdict))
        } catch {
            return .failure(error)
        }
    }

    /// Sends the round. It goes only into the database, which `redpen poll` reads, so a driven run sends it too.
    func sendRound(summary: String, verdict: ReviewVerdict) async {
        let round = rounds
        guard let engine, let subject = changes?.subject, let folder = subject.folder, !round.sending else { return }
        round.sending = true
        defer { round.sending = false }
        do {
            let id = try await engine.sendRound(folder, subject: subject.key, patch: subject.patch, summary: summary, verdict: verdict)
            round.sent = true
            round.said = "Sent. An agent running `redpen poll .` in the clone has it now; one that isn’t gets it "
                + "when it does."
            log("sent round \(id) on \(subject.key)")
            await reloadMarks()
        } catch {
            round.said = said(error)
        }
    }

    /// Copies the round as a prompt, for an agent that doesn't poll, leaving it unsent.
    func copyRound(summary: String, verdict: ReviewVerdict) async {
        switch await roundDraft(summary: summary, verdict: verdict) {
        case .success(let draft):
            DiffPasteboard.put(draft.text)
            rounds.said = "Copied as a prompt. It’s not sent, so its notes stay in the round."
        case .failure(let error):
            rounds.said = said(error)
        case nil:
            break
        }
    }
}

extension Engine {
    @concurrent func roundDraft(
        _ folder: String, subject: String, patch: String, summary: String, verdict: ReviewVerdict
    ) async throws -> RoundDraft {
        try core.roundDraft(folder: folder, subject: subject, patch: patch, summary: summary, verdict: verdict)
    }

    @concurrent func sendRound(
        _ folder: String, subject: String, patch: String, summary: String, verdict: ReviewVerdict
    ) async throws -> Int64 {
        try core.sendRound(folder: folder, subject: subject, patch: patch, summary: summary, verdict: verdict)
    }
}

/// A round of feedback: what the changes need, a summary, and the notes added to it, shown as the agent will read it.
struct RoundSheet: View {
    @Bindable var model: AppModel
    @Bindable var round: RoundState
    @State private var draft: Result<RoundDraft, Error>?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Send a Round on \(model.changes?.subject.name ?? "These Changes")").font(.headline)
                Text("For the agent writing these changes. `redpen poll .`, run in the clone, hands it over.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Picker("The changes", selection: $round.verdict) {
                ForEach(ReviewVerdict.roundOrder, id: \.self) { Text($0.roundTitle).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .disabled(round.sent)
            TextField("Summary", text: $round.summary, prompt: Text("What to do first, in Markdown"), axis: .vertical)
                .lineLimit(3...6)
                .textFieldStyle(.roundedBorder)
                .disabled(round.sent)
            preview
            if let said = round.said {
                // The sent line is Markdown, so the command it names reads as code; an error is shown as it is.
                Group { round.sent ? Text(LocalizedStringKey(said)) : Text(verbatim: said) }.font(.callout).foregroundStyle(round.sent ? Color.secondary : Color.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
            footer
        }
        .padding(20)
        .frame(width: 560)
        .task(id: RoundAsk(summary: round.summary, verdict: round.verdict)) {
            draft = await model.roundDraft(summary: round.summary, verdict: round.verdict)
        }
    }

    /// The round as the agent reads it, or why it can't go yet.
    private var preview: some View {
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
            .frame(height: 180)
            .background(Color(nsColor: .textBackgroundColor), in: .rect(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
        }
    }

    private var footer: some View {
        HStack {
            Text(counted).font(.callout).foregroundStyle(.secondary)
            Spacer()
            if round.sent {
                Button("Done") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
            } else {
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Copy as Prompt") { Task { await model.copyRound(summary: round.summary, verdict: round.verdict) } }
                    .disabled(isRefused)
                    .help("Copy the round for an agent that doesn’t poll; it stays unsent")
                Button(round.sending ? "Sending…" : "Send Round") {
                    Task { await model.sendRound(summary: round.summary, verdict: round.verdict) }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(round.sending || isRefused)
            }
        }
    }

    private var previewText: String {
        switch draft {
        case .success(let draft): draft.text
        case .failure(let error): said(error)
        case nil: ""
        }
    }

    private var isRefused: Bool {
        if case .failure = draft { true } else { false }
    }

    private var counted: String {
        guard !round.sent, case .success(let draft) = draft else { return "" }
        let notes = draft.notes.count == 1 ? "1 note" : "\(draft.notes.count) notes"
        return draft.moved > 0 ? "\(notes), \(draft.moved) whose code has changed" : notes
    }
}

private struct RoundAsk: Hashable {
    let summary: String
    let verdict: ReviewVerdict
}
