import AppKit
import SwiftUI

/// Single keys and the leader menu (Space), as the GPUI app's `shortcuts.rs` and `leader.rs` have them, beside the
/// Mac's keys in the menus rather than in place of them. They're plain keys, so they act only in the main window, only
/// while a list, the diff or the window itself has the keys, never a text field, a sheet or the palette; Settings ›
/// General turns them off.
///
/// Every key runs a command of `AppCommands`, by its id, so it does just what the menu item does and is dimmed when
/// that is. `keys-check` in a drive holds the lists here to the commands.
@MainActor
enum SingleKeys {
    /// Where a key acts: the lists (and the rest of the window), or the diff, whose own keys (`j k J K n S`, Return,
    /// Delete and Escape) stay its own (`DiffTable.keyDown`).
    enum Place: CaseIterable {
        case lists, diff
    }

    /// A key, or a sequence of keys separated by spaces (`s l`), and the command it runs where.
    struct Binding {
        let keys: String
        let command: String
        let places: [Place]
    }

    static let lists: [Place] = [.lists]
    static let diff: [Place] = [.diff]
    static let both: [Place] = [.lists, .diff]

    static let bindings: [Binding] = [
        // Vim's keys for the lists; in the diff, j and k are the diff's own, from change to change.
        Binding(keys: "j", command: "go.next", places: lists),
        Binding(keys: "k", command: "go.previous", places: lists),
        Binding(keys: "g g", command: "go.first", places: lists),
        Binding(keys: "G", command: "go.last", places: lists),
        Binding(keys: "o", command: "pull.open-browser", places: lists),
        Binding(keys: "g o", command: "pull.open-browser", places: lists),
        Binding(keys: "g s", command: "stack.open", places: lists),
        Binding(keys: "y", command: "pull.copy-link", places: lists),
        Binding(keys: "s l", command: "pull.snooze-later", places: lists),
        Binding(keys: "s t", command: "pull.snooze-tomorrow", places: lists),
        Binding(keys: "s m", command: "pull.snooze-monday", places: lists),
        Binding(keys: "s s", command: "pull.snooze-until", places: lists),
        Binding(keys: "d", command: "pull.dismiss", places: lists),
        Binding(keys: "x d", command: "repo.exclude-day", places: lists),
        Binding(keys: "x w", command: "repo.exclude-week", places: lists),
        Binding(keys: "x m", command: "repo.exclude-month", places: lists),
        Binding(keys: "x x", command: "repo.exclude-good", places: lists),
        Binding(keys: "x t", command: "repo.exclude-until", places: lists),
        Binding(keys: "m w", command: "mark.waiting-for-author", places: lists),
        Binding(keys: "m o", command: "mark.waiting-on-review", places: lists),
        Binding(keys: "m b", command: "mark.blocked", places: lists),
        Binding(keys: "m t", command: "mark.needs-testing", places: lists),
        Binding(keys: "m r", command: "mark.reviewed", places: lists),
        Binding(keys: "m m", command: "mark.other", places: lists),
        Binding(keys: "m x", command: "mark.clear", places: lists),
        Binding(keys: "u", command: "edit.undo", places: both),
        Binding(keys: "r", command: "pull.refresh", places: lists),
        Binding(keys: "/", command: "queue.find", places: lists),
        Binding(keys: "a", command: "agent.toggle", places: lists),
        Binding(keys: "c", command: "changes.show-changes", places: lists),
        Binding(keys: "i", command: "changes.show-description", places: both),
        Binding(keys: "C", command: "changes.show-checks", places: both),
        Binding(keys: "q", command: "changes.show-description", places: both),
        Binding(keys: "v", command: "diff.split", places: both),
        Binding(keys: "w", command: "diff.whitespace", places: both),
        Binding(keys: "n", command: "changes.note", places: lists),
        Binding(keys: "]", command: "tab.next", places: both),
        Binding(keys: "[", command: "tab.previous", places: both),
        // In the diff, on the note selected there.
        Binding(keys: "x", command: "changes.viewed", places: diff),
        Binding(keys: "e", command: "changes.resolve", places: diff),
        Binding(keys: "p", command: "changes.promote", places: diff),
        Binding(keys: "D", command: "changes.delete-note", places: diff),
        Binding(keys: "V", command: "changes.validate", places: diff),
        Binding(keys: "t", command: "changes.tour", places: diff),
        Binding(keys: "a", command: "agent.ask", places: diff),
    ] + (1...9).map { Binding(keys: "g \($0)", command: "open.with-\($0)", places: lists) }

    /// The keys the diff keeps for itself (`DiffTable.keyDown`): moving, noting, replying to and editing a note,
    /// What's New, Delete and Escape.
    static let diffOwn: Set<String> = ["j", "k", "J", "K", "n", "S", "r", "E"]

    /// What's typed so far of a sequence (`s` of `s l`), and the leader menu's state.
    static let state = KeyState()

    private static weak var model: AppModel?
    private static var monitor: Any?

    /// Starts listening for keys in the window `model` is the model of. Keys reach the monitor before the view with
    /// the keys, so a list's type-to-select never sees `j`.
    static func install(_ model: AppModel) {
        self.model = model
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            MainActor.assumeIsolated { route(event, in: event.window) } ? nil : event
        }
    }

    /// Where a key pressed in `window` would act now, if it would: none while a text field, a sheet or the palette
    /// has it, or another window does.
    static func place(in window: NSWindow?) -> Place? {
        guard let window, let model, window === CommandActions.window, window.attachedSheet == nil,
              !model.palette.shown, !Guides.shared.running
        else { return nil }
        switch window.firstResponder {
        case is DiffTable: return .diff
        // A field being typed in has every key; text that can only be read and selected, as a description's, hasn't.
        case let text as NSTextView: return text.isEditable || text.isFieldEditor ? nil : .lists
        case is NSText: return nil
        case is NSTableView: return .lists
        case let responder? where responder === window: return .lists
        case let view as NSView where String(describing: type(of: view)).contains("Hosting"): return .lists
        case nil: return .lists
        default: return nil
        }
    }

    /// Acts on a key pressed in `window`, saying whether it was taken. The app's key monitor and the driver's `key`
    /// both come here, so a drive checks what a keystroke does.
    static func route(_ event: NSEvent, in window: NSWindow?) -> Bool {
        guard NativeState.shared.stored.singleKeys, event.type == .keyDown,
              event.modifierFlags.isDisjoint(with: [.command, .control, .option]),
              let place = place(in: window), let model
        else {
            state.pending = []
            return false
        }
        let typed = event.characters ?? ""
        if state.leader != nil {
            leaderKey(event, typed, model: model)
            return true
        }
        // Arrows, Tab, Return, Escape and the rest are the list's and the diff's.
        guard typed.count == 1, let character = typed.first, !event.modifierFlags.contains(.function),
              character.isLetter || character.isNumber || character.isPunctuation || character.isSymbol
                  || character == " "
        else {
            state.pending = []
            return false
        }
        let key = character == " " ? "Space" : String(character)
        if state.pending.isEmpty && key == "Space" {
            state.leader = []
            return true
        }
        if state.pending.isEmpty && place == .diff && diffOwn.contains(key) { return false }
        let sequence = (state.pending + [key]).joined(separator: " ")
        let here = bindings.filter { $0.places.contains(place) }
        if let binding = here.first(where: { $0.keys == sequence }) {
            state.pending = []
            run(binding.command, model: model)
            return true
        }
        if here.contains(where: { $0.keys.hasPrefix(sequence + " ") }) {
            state.pending.append(key)
            return true
        }
        // A sequence that went nowhere takes its last key too, rather than letting it act alone.
        let wasPending = !state.pending.isEmpty
        state.pending = []
        return wasPending
    }

    /// A key while the leader menu is open: on through its groups, back with Delete, away with Escape.
    private static func leaderKey(_ event: NSEvent, _ typed: String, model: AppModel) {
        guard let path = state.leader else { return }
        if event.keyCode == 53 {
            state.leader = nil
        } else if event.keyCode == 51 {
            state.leader = path.isEmpty ? nil : Array(path.dropLast())
        } else if typed.count == 1, let key = typed.first, let entry = Leader.tree.at(path)?.child(key) {
            switch entry.kind {
            case .group:
                state.leader = path + [key]
            case .command(let id):
                state.leader = nil
                run(id, model: model)
            }
        }
    }

    /// Runs the command `id` as its menu item would; the few that are the system's (Undo) are done as it does them.
    static func run(_ id: String, model: AppModel) {
        switch id {
        case "edit.undo":
            model.undoManager?.undo()
        default:
            CommandMenus.refresh()
            AppCommands.command(id)?.perform(in: CommandContext(model: model))
        }
    }

    /// Whether a command a key names exists and can run now, for the leader menu's dimming.
    static func available(_ id: String, model: AppModel) -> Bool {
        if id == "edit.undo" { return model.undoManager?.canUndo == true }
        return AppCommands.command(id)?.available(in: CommandContext(model: model)) ?? false
    }

    /// What's wrong with the keys: a command that isn't one, or a key that's both a key and the start of a sequence
    /// in one place, which would never run. Empty when all is well.
    static func problems() -> [String] {
        var found: [String] = []
        let known = Set(AppCommands.all.map(\.id)).union(["edit.undo"])
        for binding in bindings where !known.contains(binding.command) {
            found.append("\(binding.keys) runs \(binding.command), which isn't a command")
        }
        for place in Place.allCases {
            let here = bindings.filter { $0.places.contains(place) }
            for binding in here {
                if here.contains(where: { $0.keys.hasPrefix(binding.keys + " ") }) {
                    found.append("\(binding.keys) is a key and starts a sequence in \(place)")
                }
                if here.filter({ $0.keys == binding.keys }).count > 1 {
                    found.append("\(binding.keys) is bound twice in \(place)")
                }
                if place == .diff && diffOwn.contains(String(binding.keys.prefix(1))) {
                    found.append("\(binding.keys) starts with a key the diff keeps")
                }
            }
        }
        for id in Leader.tree.commands where !known.contains(id) {
            found.append("the leader's \(id) isn't a command")
        }
        return found
    }
}

/// What's typed of a sequence, and the leader menu's path, which the window shows.
@MainActor @Observable
final class KeyState {
    var pending: [String] = []
    /// The leader menu's group open, by the keys pressed after Space; none while it's closed.
    var leader: [Character]?

    func openLeader() { leader = [] }
}

/// The leader menu: every command behind Space, in groups, with a panel saying what each next key does.
struct Leader {
    enum Kind {
        case group
        case command(String)
    }

    let key: Character
    let title: String
    let kind: Kind
    var children: [Leader] = []

    static func group(_ key: Character, _ title: String, _ children: [Leader]) -> Leader {
        Leader(key: key, title: title, kind: .group, children: children)
    }

    static func run(_ key: Character, _ title: String, _ id: String) -> Leader {
        Leader(key: key, title: title, kind: .command(id))
    }

    func child(_ key: Character) -> Leader? { children.first { $0.key == key } }

    func at(_ path: [Character]) -> Leader? {
        path.reduce(Optional(self)) { $0?.child($1) }
    }

    /// Every command in it, at any depth.
    var commands: [String] {
        switch kind {
        case .command(let id): [id]
        case .group: children.flatMap(\.commands)
        }
    }

    private static let marks = group("m", "mark", [
        run("w", "waiting for author", "mark.waiting-for-author"),
        run("o", "waiting on review", "mark.waiting-on-review"),
        run("b", "blocked", "mark.blocked"),
        run("t", "needs testing", "mark.needs-testing"),
        run("r", "reviewed", "mark.reviewed"),
        run("m", "a word of your own…", "mark.other"),
        run("x", "take them all off", "mark.clear"),
    ])

    static let tree = group(" ", "Space", [
        group("p", "pull request", [
            run("o", "open in browser", "pull.open-browser"),
            run("y", "copy link", "pull.copy-link"),
            run("b", "copy branch name", "pull.copy-branch"),
            run("d", "dismiss", "pull.dismiss"),
            run("r", "refresh it", "pull.refresh"),
            run("u", "undo", "edit.undo"),
            run("t", "keep in a tab", "tab.keep"),
            group("s", "snooze", [
                run("l", "3 hours", "pull.snooze-later"),
                run("t", "tomorrow", "pull.snooze-tomorrow"),
                run("m", "Monday", "pull.snooze-monday"),
                run("s", "until…", "pull.snooze-until"),
            ]),
            marks,
            group("c", "on the forge", [
                run("k", "comment…", "forge.comment"),
                run("a", "approve…", "forge.approve"),
                run("x", "ask for changes…", "forge.request-changes"),
                run("v", "ask for reviews…", "forge.reviewers"),
                run("s", "squash and merge…", "forge.squash"),
                run("g", "merge…", "forge.merge"),
                run("b", "rebase and merge…", "forge.rebase"),
                run("w", "merge when it’s ready…", "forge.merge-when-ready"),
                run("u", "bring up to date with its base", "forge.update-branch"),
                run("r", "ready for review", "forge.ready"),
                run("d", "a draft again", "forge.draft"),
                run("l", "add labels…", "forge.add-labels"),
                run("e", "take labels off…", "forge.remove-labels"),
                run("c", "close…", "forge.close"),
                run("o", "reopen", "forge.reopen"),
            ]),
        ]),
        group("c", "changes", [
            run("c", "show the changes", "changes.show-changes"),
            run("d", "description", "changes.show-description"),
            run("k", "checks", "changes.show-checks"),
            run("t", "tour", "changes.tour"),
            run("s", "only what’s new", "diff.since"),
            run("v", "side by side or one column", "diff.split"),
            run("x", "file viewed", "changes.viewed"),
            run("h", "hide whitespace changes", "diff.whitespace"),
            run("o", "whole files", "diff.whole-files"),
            run("y", "copy the file’s path", "changes.copy-path"),
            run("n", "add a note", "changes.note"),
            run("a", "validate the comment…", "changes.validate"),
            run("w", "write your review…", "changes.review"),
        ]),
        group("q", "ask the agent", [
            run("a", "ask…", "agent.ask"),
            run("p", "review it with specialists", "ask.specialists"),
            run("x", "stop the specialists", "ask.stop-specialists"),
            run(".", "stop answering", "agent.stop"),
            run("0", "this pull request or all", "agent.scope"),
        ] + (1...9).map { run(Character("\($0)"), "prompt \($0)", "ask.pull-\($0)") }),
        group("x", "exclude repository", [
            run("d", "for a day", "repo.exclude-day"),
            run("w", "for a week", "repo.exclude-week"),
            run("m", "for a month", "repo.exclude-month"),
            run("x", "for good", "repo.exclude-good"),
            run("t", "until…", "repo.exclude-until"),
            run("o", "show only this one", "repo.only"),
            run("e", "show every one", "repo.every"),
        ]),
        group("s", "stack", [
            run("o", "open on GitHub", "stack.open"),
            run("l", "copy gh stack link", "stack.link"),
            run("m", "copy gh stack merge to here", "stack.merge"),
            run("u", "up the stack", "go.stack-up"),
            run("d", "down the stack", "go.stack-down"),
        ]),
        group("v", "view", [
            run("a", "the agent", "agent.toggle"),
            run("n", "notes on the diff", "diff.show-notes"),
            run("f", "forge comments on the diff", "diff.show-forge"),
            run("h", "house notes on the diff", "diff.show-house"),
            run("t", "tour on the diff", "diff.show-tour"),
            run("e", "everything on the diff", "diff.show-all"),
            run("r", "group by repository", "lists.group-by-repo"),
            run("+", "bigger text", "view.bigger-text"),
            run("-", "smaller text", "view.smaller-text"),
            run("0", "actual size", "view.actual-text"),
        ]),
        group("t", "tabs", [
            run("t", "keep in a tab", "tab.keep"),
            run("w", "close the tab", "tab.close"),
            run("n", "next tab", "tab.next"),
            run("p", "previous tab", "tab.previous"),
        ]),
        group("g", "go", [
            run("o", "pull request in browser", "pull.open-browser"),
            run("s", "stack on GitHub", "stack.open"),
            run("g", "top", "go.first"),
            run("e", "bottom", "go.last"),
            run("n", "next", "go.next"),
            run("p", "previous", "go.previous"),
        ] + Place.allCases.enumerated().map { index, place in
            run(Character("\(index + 1)"), place.title.lowercased(), "go.\(place.rawValue)")
        }),
        run("/", "filter", "queue.find"),
        group("f", "saved searches", [
            run("/", "filter", "queue.find"),
            run("s", "save this search", "lists.save-search"),
        ]),
        marks,
        run("r", "refresh", "queue.refresh"),
        run(":", "command palette", "app.palette"),
        group("h", "help", [
            run("t", "tour", "help.tour"),
            run("r", "how to review a pull request", "help.guide-review"),
            run("q", "how to triage the queue", "help.guide-triage"),
            run("b", "how to review a branch", "help.guide-local"),
            run("a", "how to work with the agent", "help.guide-agent"),
            run("w", "welcome", "help.welcome"),
        ]),
    ])
}

/// The leader menu's panel, over the bottom of the window while it's open: where you are, and each next key.
struct LeaderPanel: View {
    let model: AppModel
    private var state: KeyState { SingleKeys.state }

    var body: some View {
        if let path = state.leader, let group = Leader.tree.at(path) {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(verbatim: (["Space"] + path.map { String($0) }).joined(separator: " "))
                        .font(.headline.monospaced())
                    Text(group.title == "Space" ? "Every command, a key at a time" : group.title.capitalized)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text("Delete goes back, Escape closes").font(.caption).foregroundStyle(.tertiary)
                }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), alignment: .leading)], alignment: .leading,
                          spacing: 6) {
                    ForEach(group.children, id: \.key) { entry in
                        LeaderEntry(entry: entry, enabled: enabled(entry))
                    }
                }
            }
            .padding(14)
            .frame(maxWidth: 760)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.separator))
            .shadow(radius: 12, y: 4)
            .padding(20)
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    private func enabled(_ entry: Leader) -> Bool {
        switch entry.kind {
        case .group: entry.commands.contains { SingleKeys.available($0, model: model) }
        case .command(let id): SingleKeys.available(id, model: model)
        }
    }
}

private struct LeaderEntry: View {
    let entry: Leader
    let enabled: Bool

    var body: some View {
        HStack(spacing: 8) {
            Text(verbatim: String(entry.key))
                .font(.body.monospaced().weight(.semibold))
                .frame(minWidth: 22)
                .padding(.vertical, 1)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 4))
            if case .group = entry.kind {
                Text(entry.title).foregroundStyle(.tint) + Text(verbatim: " …").foregroundStyle(.secondary)
            } else {
                Text(entry.title)
            }
        }
        .opacity(enabled ? 1 : 0.4)
    }
}
