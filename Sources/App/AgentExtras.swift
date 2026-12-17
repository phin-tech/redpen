import AppKit
import SwiftUI

extension AgentModel {
    /// Ties what the agent's other work changes to the window: a new agent chosen is named in the panel, notes a
    /// review by specialists or a validator kept are read again, and so are the conversations they added to.
    func wire(to model: AppModel) {
        setup.onChange = { [weak self] in self?.nameAgain() }
        specialists.onFinished = { [weak self, weak model] key in
            guard let self, let model else { return }
            Task {
                if model.changes?.subject.pull == key { await model.reloadMarks() }
                await self.readAgainIfChanged(model.pull?.key == key ? model.agentTopic : nil)
            }
        }
        validating.onKept = { [weak self, weak model] in
            guard let self, let model else { return }
            Task {
                await model.reloadMarks()
                await self.readAgainIfChanged(model.agentTopic)
            }
        }
    }

    /// Reads the agent's name again, after Settings changed which it is.
    func nameAgain() {
        guard let engine else { return }
        Task { agentName = await engine.agentName() }
    }

    /// Reads the conversation about `topic` again if something outside the panel has added to it since it was read:
    /// `redpen review`, a review by specialists, a validator. Not while its agent is running, whose own turns the panel
    /// already has.
    func readAgainIfChanged(_ topic: String?) async {
        guard let engine, let thread = threads[topic], !thread.running, !thread.busy else { return }
        let stamp = await engine.transcriptStamp(topic)
        guard stamp != thread.stamp, !thread.running, !thread.busy else { return }
        thread.stamp = stamp
        thread.said = await engine.agentTranscript(topic)
        thread.revision += 1
    }

    /// The `/` commands for a review by specialists, beside the prompts: `/specialists` and `/stop-specialists`, as
    /// the GPUI panel has them.
    static let specialistSlashes: [(slash: String, name: String, command: String)] = [
        ("specialists", "Review It with Specialists", "ask.specialists"),
        ("stop-specialists", "Stop the Specialists", "ask.stop-specialists"),
    ]
}

extension Engine {
    @concurrent func transcriptStamp(_ topic: String?) async -> Int64 {
        core.agentTranscriptStamp(topic: topic)
    }

    @concurrent func agentName() async -> String { core.agentName() }
}

/// While a review by specialists runs, or a validator, a line at the top of the Agent panel saying so, with Stop; and
/// what the last one came to.
struct AgentWorkBanner: View {
    let model: AppModel

    var body: some View {
        let specialists = model.agent.specialists
        let validating = model.agent.validating
        let visible = specialists.topic != nil || specialists.said != nil || !validating.running.isEmpty
            || validating.said != nil
        if visible {
            VStack(alignment: .leading, spacing: 6) {
                if let topic = specialists.topic {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        VStack(alignment: .leading, spacing: 1) {
                            Text("Specialists are reviewing \(topic)").font(.callout.weight(.medium))
                            if let doing = specialists.doing {
                                Text(doing).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                        Spacer()
                        CommandButton(id: "ask.stop-specialists", model: model, title: "Stop")
                            .controlSize(.small)
                    }
                } else if let said = specialists.said {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: said.worked ? "checkmark.seal.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(said.worked ? .green : .red)
                        Text(said.text).lineLimit(4)
                    }
                    .font(.callout)
                    .foregroundStyle(said.worked ? Color.primary : .red)
                }
                ForEach(validating.running, id: \.self) { place in
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Validating \(place)").font(.callout).lineLimit(1)
                    }
                }
                if validating.running.isEmpty, let said = validating.said {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: "checkmark.bubble.fill").foregroundStyle(.tint)
                        Text(said).lineLimit(4)
                    }
                    .font(.callout)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.bar)
            .overlay(alignment: .bottom) { Divider() }
        }
    }
}

/// What went wrong, in the engine's words: `said(_:)`, by a name the models with a `said` of their own can call.
func describe(_ error: Error) -> String { said(error) }
