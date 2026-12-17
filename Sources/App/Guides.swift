import SwiftUI

/// Help's tours, as the GPUI app's `guides.rs`: Take a Tour and How To, each a few cards over the window, pointing at
/// where things are. Those that show the window run over the made-up pull requests (`Examples.swift`); Local Changes
/// and the Agent can't run on those, so theirs are told in cards alone, wherever they're asked for.
enum Guide: String, CaseIterable {
    case overview, review, triage, local, agent

    var title: String {
        switch self {
        case .overview: "Take a Tour"
        case .review: "How to Review a Pull Request"
        case .triage: "How to Triage the Queue"
        case .local: "How to Review a Branch"
        case .agent: "How to Work with the Agent"
        }
    }

    /// Whether it shows the window, and so runs over the made-up pull requests.
    var showsWindow: Bool { self == .overview || self == .review || self == .triage }

    /// What the window needs before a step is shown, so what it points at is there.
    enum Setup {
        case select
        case showing(PullShowing)
    }

    struct Step {
        let title: String
        let body: String
        /// The part of the window it points at (`guideTarget`), if any.
        var target: String?
        var setup: [Setup] = []
    }

    @MainActor var steps: [Step] {
        let key = Self.key
        switch self {
        case .overview:
            return [
                Step(title: "A Quick Look Around",
                     body: "These pull requests are made up, so try anything: nothing you do here is kept. Escape "
                         + "ends the tour, and → goes on.", setup: [.showing(.description)]),
                Step(title: "Places",
                     body: "Everything, the Review Queue, your own pull requests and the repositories you follow, "
                         + "each with how many are in it. Saved Searches and Local Changes are under them.",
                     target: "sidebar"),
                Step(title: "Your Pull Requests",
                     body: "What’s waiting on your review comes first, then the ones you opened by whose move it "
                         + "is, then the repositories you follow. \(key("go.next")) and \(key("go.previous")) move "
                         + "through them, and \(key("queue.find")) filters them.", target: "lists"),
                Step(title: "The Pull Request",
                     body: "The selected one shows here, beside the queue. \(key("changes.show-changes")) opens "
                         + "its changes in its place, to leave notes in ink and send them as a review.",
                     target: "pull", setup: [.select]),
                Step(title: "Every Command",
                     body: "\(key("app.leader")) lists the keys one at a time, and \(key("app.palette")) finds any "
                         + "command by name, these tours too. Every command is in the menus with its key. That’s "
                         + "the tour: it’s in the Help menu whenever you want it again."),
            ]
        case .review:
            return [
                Step(title: "How to Review a Pull Request",
                     body: "From a pull request in the lists to the review on its Forge, on a made-up one. Nothing "
                         + "here is kept or sent.", setup: [.showing(.description)]),
                Step(title: "Pick One",
                     body: "Select a pull request with \(key("go.next")) and \(key("go.previous")), or a click. "
                         + "\(key("changes.show-changes")) opens its changes.", target: "lists", setup: [.select]),
                Step(title: "Read the Changes",
                     body: "j and k move between changes, ⇧J and ⇧K between files. Notes already on them, from "
                         + "the Forge, a House note file or an agent, show on their lines.",
                     target: "pull", setup: [.select, .showing(.changes)]),
                Step(title: "Leave a Note",
                     body: "n, or \(key("changes.note")), notes the selected lines. A note is in ink: yours alone, "
                         + "and not on the Forge. \(key("changes.resolve")) resolves the one selected.",
                     target: "pull", setup: [.select, .showing(.changes)]),
                Step(title: "Promote What’s Worth Sending",
                     body: "\(key("changes.promote")) promotes a note into your review. The ones you don’t "
                         + "promote stay yours.", target: "pull", setup: [.select, .showing(.changes)]),
                Step(title: "Write the Review",
                     body: "\(key("changes.review")) puts the promoted notes together as one review. "
                         + "\(key("changes.show-description")) goes back to the description.",
                     target: "pull", setup: [.select, .showing(.changes)]),
            ]
        case .triage:
            return [
                Step(title: "How to Triage the Queue",
                     body: "Most of the queue takes a key. This is on made-up pull requests, so try them: nothing "
                         + "you do here is kept.", setup: [.showing(.description)]),
                Step(title: "Move and Look",
                     body: "\(key("go.next")) and \(key("go.previous")) move through the lists, and the one "
                         + "selected shows beside them. \(key("pull.open-browser")) opens it in the browser.",
                     target: "lists", setup: [.select]),
                Step(title: "Snooze",
                     body: "Put one off: \(key("pull.snooze-later")) for 3 hours, \(key("pull.snooze-tomorrow")) "
                         + "until tomorrow, \(key("pull.snooze-monday")) until Monday.", target: "lists",
                     setup: [.select]),
                Step(title: "Dismiss",
                     body: "\(key("pull.dismiss")) dismisses one until something happens on it. "
                         + "\(key("edit.undo")) undoes the last thing you did.", target: "lists", setup: [.select]),
                Step(title: "Mark",
                     body: "\(key("mark.reviewed")) marks it reviewed, and \(key("mark.other")) a word of your own. "
                         + "A mark hides nothing, and the Forge never sees it.", target: "lists", setup: [.select]),
                Step(title: "Filter, and Keep a Filter",
                     body: "\(key("queue.find")) narrows the lists. \(key("lists.save-search")) keeps what "
                         + "you’ve typed as a Saved Search, which ⌃1 to ⌃9 and the Go menu jump back to.",
                     target: "sidebar"),
            ]
        case .local:
            return [
                Step(title: "How to Review a Branch Before It’s a Pull Request",
                     body: "Local Changes are a branch in a clone on your Mac, reviewed before anyone has opened a "
                         + "pull request. It needs a clone of your own, so this one tells you how, and doesn’t run."),
                Step(title: "Open a Clone",
                     body: "\(key("local.open")) asks for a folder. You get the branch’s commits since it left the "
                         + "default branch, and whatever isn’t committed yet, in the same changes view a pull "
                         + "request has."),
                Step(title: "Notes Stay Here",
                     body: "Notes and promoting work as they do on a pull request, except that no Forge has seen "
                         + "the branch, so none of it goes to one."),
                Step(title: "Tell the Agent",
                     body: "An agent writing the branch reads your notes with the Red Pen skill. Install it, and "
                         + "the `redpen` command, from the Red Pen menu or Settings."),
            ]
        case .agent:
            return [
                Step(title: "How to Work with the Agent",
                     body: "The agent talks about your own pull requests, which made-up ones aren’t, so this one "
                         + "tells you how, and doesn’t run."),
                Step(title: "The Agent Panel",
                     body: "\(key("agent.toggle")) shows it on the right, with a conversation for each pull "
                         + "request. It reads the one that’s selected. Which agent it is, is in Settings."),
                Step(title: "Ask",
                     body: "\(key("agent.ask")) asks it anything, and the Ask menu has prompts ready about the "
                         + "selected pull request or all of them, as Review It with Specialists."),
                Step(title: "What It Can Reach",
                     body: "It’s given Red Pen’s tools: your queue and any pull request’s diff, as an MCP server "
                         + "or as the `redpen` command. Install the command and the skill from the Red Pen menu "
                         + "or Settings."),
            ]
        }
    }

    /// A command's keys as the tours say them: its single key, then its menu key, as `d (⌘⌫)`.
    @MainActor static func key(_ id: String) -> String {
        if id == "app.leader" { return "Space" }
        let single = SingleKeys.bindings.first { $0.command == id }?.keys
        let menu = id == "edit.undo" ? "⌘Z" : AppCommands.command(id)?.key?.symbol
        switch (single, menu) {
        case let (single?, menu?): return "\(single) (\(menu))"
        case let (single?, nil): return single
        case let (nil, menu?): return menu
        default: return AppCommands.command(id)?.name ?? id
        }
    }
}

/// The tour being taken, and where the parts of the window it points at are.
@MainActor @Observable
final class Guides {
    static let shared = Guides()

    var guide: Guide?
    var index = 0
    /// Each part's frame, in the window, by its name.
    var targets: [String: CGRect] = [:]
    /// What was last done that a drive can check.
    var said: String?

    var running: Bool { guide != nil }
    var step: Guide.Step? { guide.flatMap { $0.steps[safe: index] } }

    private weak var model: AppModel?

    func wire(_ model: AppModel) { self.model = model }

    /// Takes `guide`: here, if it's told in cards or these are the made-up pull requests, else in the made-up ones.
    func take(_ guide: Guide) {
        if guide.showsWindow && !Examples.running {
            Examples.open(guide: guide)
        } else {
            start(guide)
        }
    }

    func start(_ guide: Guide) {
        self.guide = guide
        index = 0
        prepare()
        said = "started \(guide.rawValue)"
    }

    func next() {
        guard let guide else { return }
        if index + 1 < guide.steps.count {
            index += 1
            prepare()
        } else {
            end()
        }
    }

    func back() {
        guard index > 0 else { return }
        index -= 1
        prepare()
    }

    func end() {
        said = "ended \(guide?.rawValue ?? "nothing")"
        guide = nil
        index = 0
    }

    /// Does what the step needs of the window.
    private func prepare() {
        guard let model, let step else { return }
        for setup in step.setup {
            switch setup {
            case .select:
                if model.selectedPull == nil { model.selectedPull = model.visibleSections.first?.pulls.first?.key }
            case .showing(let showing):
                model.reviewing.showing = showing
            }
        }
    }
}

extension View {
    /// Names this part of the window for the tours to point at.
    func guideTarget(_ name: String) -> some View {
        onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frame in
            Guides.shared.targets[name] = frame
        }
    }
}

/// The tour's card, over the window, beside what it points at, which is outlined.
struct GuideOverlay: View {
    @State private var origin = CGRect.zero
    private var guides: Guides { Guides.shared }

    var body: some View {
        ZStack(alignment: .topLeading) {
            Color.clear
            if let guide = guides.guide, let step = guides.step {
                let target = step.target.flatMap { guides.targets[$0] }
                    .map { $0.offsetBy(dx: -origin.minX, dy: -origin.minY) }
                if let target {
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(Color.accentColor, lineWidth: 3)
                        .frame(width: target.width - 8, height: target.height - 8)
                        .offset(x: target.minX + 4, y: target.minY + 4)
                        .allowsHitTesting(false)
                }
                GuideCard(guide: guide, step: step, index: guides.index)
                    .frame(width: 340)
                    .fixedSize(horizontal: false, vertical: true)
                    .offset(place(beside: target))
            }
        }
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { origin = $0 }
        .animation(.snappy, value: guides.index)
    }

    /// Where the card goes: right of a target with room there, else inside its left edge; with none, centred.
    private func place(beside target: CGRect?) -> CGSize {
        guard let target else {
            return CGSize(width: max(20, (origin.width - 340) / 2), height: max(60, origin.height / 2 - 120))
        }
        let right = target.maxX + 16
        let x = right + 340 < origin.width ? right : max(20, min(target.minX + 24, origin.width - 360))
        return CGSize(width: x, height: max(60, min(target.minY + 60, origin.height - 260)))
    }
}

private struct GuideCard: View {
    let guide: Guide
    let step: Guide.Step
    let index: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(guide.title.uppercased()).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
            Text(step.title).font(.title3.weight(.semibold))
            Text(step.body).fixedSize(horizontal: false, vertical: true)
            HStack {
                Text("\(index + 1) of \(guide.steps.count)").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("End") { Guides.shared.end() }
                    .keyboardShortcut(.cancelAction)
                if index > 0 {
                    Button("Back") { Guides.shared.back() }
                        .keyboardShortcut(.leftArrow, modifiers: [])
                }
                Button(index + 1 == guide.steps.count ? "Done" : "Next") { Guides.shared.next() }
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.borderedProminent)
                // → goes on too, as the first card says.
                Button("") { Guides.shared.next() }
                    .keyboardShortcut(.rightArrow, modifiers: [])
                    .frame(width: 0, height: 0).opacity(0).accessibilityHidden(true)
            }
        }
        .padding(16)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.separator))
        .shadow(color: .black.opacity(0.2), radius: 16, y: 6)
    }
}
