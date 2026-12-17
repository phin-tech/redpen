import AppKit
import SwiftUI

/// Every command, in one list, in each menu's order. The menu bar, the rows' menus, the toolbar buttons that do what a
/// menu item does, and the command palette are all made from it; `commands` in a drive holds the menu bar to it.
///
/// To add one: put it here in its menu's order, with an id of the menu's word and what it does (`pull.copy-link`), a
/// key that `KEYS.md` says is free, and `isEnabled` saying when it can run. `run` looks up what it acts on in the
/// context it's given, never in anything kept from when the menu was drawn.
@MainActor
enum AppCommands {
    static let all: [AppCommand] =
        app + aroundApp + file + edit + viewTop + view + Shell.viewCommands + pullRequest + pullRequestTriage
        + openWith + Tabs.pullCommands + go + ask + changes + conflicts + Shell.helpCommands

    static func command(_ id: String) -> AppCommand? { byID[id] }
    private static let byID = Dictionary(all.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

    /// Runs the command `id` on the window's model now, as its menu item would.
    static func run(_ id: String, _ model: AppModel) {
        command(id)?.perform(in: CommandContext(model: model))
    }

    // MARK: The app menu, File and Edit

    static let app: [AppCommand] = [
        AppCommand(id: "app.check-updates", name: "Check for Updates…", place: MenuPlace(spot: .app),
                   keywords: ["sparkle", "upgrade", "version"]) { _ in
            UpdateChecker.shared.checkForUpdates()
        },
        AppCommand(id: "app.add-account", name: "Add Account…", place: MenuPlace(spot: .app),
                   keywords: ["github", "forgejo", "gitea", "token", "settings"]) { context in
            context.model.preferences.pane = .accounts
            context.model.preferences.addingAccount = true
            CommandActions.openSettings?()
        },
    ]

    static let file: [AppCommand] = [
        AppCommand(id: "local.open", name: "Open Local Changes…", place: MenuPlace(spot: .file), key: CommandKey("o"),
                   keywords: ["folder", "branch", "clone"]) { $0.model.chooseFolder() },
        AppCommand(id: "plan.open", name: "Open Plan…", place: MenuPlace(spot: .file),
                   keywords: ["plan", "markdown", "spec", "design", "review"]) { $0.model.choosePlanFile() },
        AppCommand(id: "queue.pick", name: "Review a Pull Request…", place: MenuPlace(spot: .file),
                   key: CommandKey("o", [.command, .shift]),
                   keywords: ["pick", "address", "url", "link", "track", "closed", "merged"]) { $0.model.askPick() },
        AppCommand(id: "local.reload", name: "Read the Local Changes Again", place: MenuPlace(spot: .file),
                   keywords: ["reload", "refresh"], windowBound: true,
                   isEnabled: { if case .local = $0.model.destination { true } else { false } }) { context in
            if case .local(let folder) = context.model.destination {
                Task { await context.model.loadChanges(folder) }
            }
        },
    ]

    static let edit: [AppCommand] = [
        AppCommand(id: "queue.find", name: "Find Pull Requests", place: MenuPlace(spot: .edit), key: CommandKey("f"),
                   keywords: ["search", "filter"]) { $0.model.searchFocused = true },
    ]

    // MARK: View

    static let viewTop: [AppCommand] = [
        // Not dimmed while refreshing: a second refresh is ignored.
        AppCommand(id: "queue.refresh", name: "Refresh", place: MenuPlace(spot: .viewTop), key: CommandKey("r"),
                   keywords: ["fetch", "forge", "update"]) { context in Task { await context.model.refresh() } },
        AppCommand(id: "queue.reload", name: "Read the Lists Again", place: MenuPlace(spot: .viewTop),
                   key: CommandKey("r", [.command, .option]), keywords: ["reload"]) { context in
            Task { await context.model.reload() }
        },
    ] + refreshAccounts + [
        AppCommand(id: "app.palette", name: "Command Palette…", place: MenuPlace(spot: .viewTop, section: 1),
                   key: CommandKey("k"), keywords: ["commands", "search", "run", "jump"]) { context in
            context.model.palette.open()
        },
    ]

    static let view: [AppCommand] = [
        AppCommand(id: "lists.group-by-repo", name: "Group by Repository", place: MenuPlace(spot: .view),
                   keywords: ["sections"], isOn: { $0.model.lists.groupByRepo }) { context in
            let grouped = !context.model.lists.groupByRepo
            Task { await context.model.setGroupByRepo(grouped) }
        },
        AppCommand(id: "agent.toggle", name: "Show or Hide the Agent", place: MenuPlace(spot: .view),
                   key: CommandKey("a", [.command, .option]), keywords: ["panel", "inspector", "chat"]) { context in
            context.model.agent.shown.toggle()
        },
        // The toolbar's Tour toggle, with the inspector's own key on the Mac.
        AppCommand(id: "changes.tour", name: "Show or Hide the Tour", place: MenuPlace(spot: .view),
                   key: CommandKey("i", [.command, .option]), keywords: ["inspector", "diagram"], windowBound: true,
                   isEnabled: { $0.model.showsLocalChanges || $0.model.showsPullChanges }) { context in
            context.model.showsTour.toggle()
        },
        AppCommand(id: "diff.next-change", name: "Next Change", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey(key: .downArrow, [.command, .control]), keywords: ["hunk", "diff"]) { context in
            context.model.diff.ask(.nextChange)
        },
        AppCommand(id: "diff.previous-change", name: "Previous Change", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey(key: .upArrow, [.command, .control]), keywords: ["hunk", "diff"]) { context in
            context.model.diff.ask(.previousChange)
        },
        AppCommand(id: "diff.next-file", name: "Next File", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey(key: .downArrow, [.command, .control, .option]), keywords: ["diff"]) { context in
            context.model.diff.ask(.nextFile)
        },
        AppCommand(id: "diff.previous-file", name: "Previous File", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey(key: .upArrow, [.command, .control, .option]), keywords: ["diff"]) { context in
            context.model.diff.ask(.previousFile)
        },
        AppCommand(id: "diff.whitespace", name: "Hide Whitespace", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey("w", [.command, .control]), keywords: ["spaces", "indentation", "diff"],
                   isOn: { $0.model.diff.hidesWhitespace }) { context in
            let hides = !context.model.diff.hidesWhitespace
            Task { await context.model.setHidesWhitespace(hides) }
        },
        AppCommand(id: "diff.split", name: "Side by Side", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey("b", [.command, .control]), keywords: ["split", "columns", "diff"],
                   isOn: { $0.model.diff.split }) { $0.model.diff.split.toggle() },
        AppCommand(id: "diff.whole-files", name: "Show Whole Files", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey("a", [.command, .control]), keywords: ["context", "unfold", "expand", "clone"],
                   isEnabled: { $0.showsChanges && $0.model.changes?.look.wide != nil },
                   isOn: { $0.model.diff.wholeFiles }) { $0.model.diff.wholeFiles.toggle() },
        AppCommand(id: "diff.since", name: "Show Only What’s New", place: MenuPlace(spot: .view, section: 1),
                   key: CommandKey("n", [.command, .control]), keywords: ["since", "last looked", "new commits"],
                   isEnabled: { $0.showsChanges && $0.model.changes?.look.since != nil },
                   isOn: { $0.model.changes?.look.sincePatch != nil }) { context in
            Task { await context.model.toggleSince() }
        },
    ] + DiffLayer.allCases.map { layer in
        AppCommand(id: "diff.show-\(layer.rawValue)", name: layer.title,
                   place: MenuPlace(spot: .view, section: 1, submenu: "On the Diff"),
                   keywords: ["show", "hide", "layer", "diff"], isOn: { !$0.model.diff.hidden.contains(layer) }) {
            $0.model.toggle(layer)
        }
    } + [
        AppCommand(id: "diff.show-all", name: "Show All", place: MenuPlace(spot: .view, section: 1,
                   submenu: "On the Diff", subsection: 1), keywords: ["layers", "notes", "comments"],
                   isEnabled: { !$0.model.diff.hidden.isEmpty }) { $0.model.diff.hidden = [] },
    ]

    // MARK: Pull Request

    private static func pullCommand(
        _ id: String, _ name: String, _ place: MenuPlace, key: CommandKey? = nil, keywords: [String] = [],
        symbol: String? = nil, isShown: @escaping (CommandContext) -> Bool = { _ in true },
        isEnabled: @escaping (PullRow) -> Bool = { _ in true },
        _ run: @escaping (CommandContext, PullRow) -> Void
    ) -> AppCommand {
        AppCommand(id: id, name: name, place: place, key: key, keywords: keywords, inRowMenu: true, symbol: symbol,
                   isShown: isShown, isEnabled: { $0.pull.map(isEnabled) ?? false }) { context in
            if let pull = context.pull { run(context, pull) }
        }
    }

    private static func forge(_ id: String, _ name: String, section: Int, ask: ForgeAsk,
                              keywords: [String] = [], isEnabled: @escaping (PullRow) -> Bool = { _ in true })
        -> AppCommand {
        pullCommand(id, name, MenuPlace(spot: .pullRequest, submenu: "On the Forge", subsection: section),
                    keywords: keywords + ["forge"], isEnabled: isEnabled) { context, pull in
            context.model.ask(ask, about: pull)
        }
    }

    private static func forge(_ id: String, _ name: String, section: Int, action: ForgeAction,
                              keywords: [String] = [], isShown: @escaping (CommandContext) -> Bool = { _ in true },
                              isEnabled: @escaping (PullRow) -> Bool = { _ in true })
        -> AppCommand {
        pullCommand(id, name, MenuPlace(spot: .pullRequest, submenu: "On the Forge", subsection: section),
                    keywords: keywords + ["forge"], isShown: isShown, isEnabled: isEnabled) { context, pull in
            Task { await context.model.act(action, on: pull) }
        }
    }

    /// Whether it's still open: a closed or merged one (a pick, `Picks.swift`) can't be merged, closed or approved.
    private static let isOpen: (PullRow) -> Bool = { $0.state == .open }

    private static let snooze = MenuPlace(spot: .pullRequest, section: 1, submenu: "Snooze")
    private static func exclude(_ subsection: Int = 0) -> MenuPlace {
        MenuPlace(spot: .pullRequest, section: 2, submenu: "Exclude the Repository", subsection: subsection)
    }

    static let pullRequest: [AppCommand] = [
        pullCommand("pull.open-browser", "Open in Browser", MenuPlace(spot: .pullRequest),
                    key: CommandKey("o", [.command, .option]), keywords: ["web", "github", "safari"], symbol: "safari") { _, pull in
            CommandActions.open(pull.url)
        },
        pullCommand("pull.copy-link", "Copy Link", MenuPlace(spot: .pullRequest), keywords: ["url", "address"], symbol: "link") {
            copy($1.url)
        },
        pullCommand("pull.copy-branch", "Copy Branch Name", MenuPlace(spot: .pullRequest),
                    key: CommandKey("c", [.command, .shift]), keywords: ["git"],
                    symbol: "arrow.triangle.branch") { copy($1.branch) },
        // What this app can't do yet, the current one can.
        pullCommand("pull.open-redpen", "Open in Red Pen", MenuPlace(spot: .pullRequest),
                    keywords: ["gpui"], symbol: "arrow.up.forward.app") { _, pull in
            if let escaped = pull.url.addingPercentEncoding(withAllowedCharacters: .alphanumerics) {
                CommandActions.open("redpen:pull/\(escaped)")
            }
        },
        forge("forge.comment", "Comment…", section: 0, ask: .comment),
        forge("forge.approve", "Approve…", section: 0, ask: .approve, keywords: ["review", "lgtm"],
              isEnabled: isOpen),
        forge("forge.request-changes", "Request Changes…", section: 0, ask: .requestChanges, keywords: ["review"],
              isEnabled: isOpen),
        pullCommand("forge.squash", ForgeMerge.squash.menuTitle,
                    MenuPlace(spot: .pullRequest, submenu: "On the Forge", subsection: 1), keywords: ["forge"],
                    isEnabled: isOpen) { $0.model.confirm(.squash, of: $1) },
        pullCommand("forge.merge", ForgeMerge.merge.menuTitle,
                    MenuPlace(spot: .pullRequest, submenu: "On the Forge", subsection: 1), keywords: ["forge"],
                    isEnabled: isOpen) { $0.model.confirm(.merge, of: $1) },
        pullCommand("forge.rebase", ForgeMerge.rebase.menuTitle,
                    MenuPlace(spot: .pullRequest, submenu: "On the Forge", subsection: 1),
                    keywords: ["forge", "merge"], isEnabled: isOpen) { $0.model.confirm(.rebase, of: $1) },
        pullCommand("forge.merge-when-ready", ForgeMerge.whenReady.menuTitle,
                    MenuPlace(spot: .pullRequest, submenu: "On the Forge", subsection: 1),
                    keywords: ["forge", "auto-merge"], isEnabled: isOpen) { $0.model.confirm(.whenReady, of: $1) },
        forge("forge.update-branch", "Update Branch", section: 1, action: .updateBranch,
              keywords: ["base", "rebase"], isEnabled: isOpen),
        forge("forge.ready", "Mark Ready for Review", section: 2, action: .readyForReview, keywords: ["draft"],
              isShown: { $0.pull?.draft == true }, isEnabled: isOpen),
        forge("forge.draft", "Convert to Draft", section: 2, action: .convertToDraft,
              isShown: { $0.pull?.draft != true }, isEnabled: isOpen),
        forge("forge.reviewers", "Request Reviewers…", section: 2, ask: .reviewers),
        forge("forge.add-labels", "Add Labels…", section: 2, ask: .addLabels),
        forge("forge.remove-labels", "Remove Labels…", section: 2, ask: .removeLabels),
        forge("forge.close", "Close…", section: 3, ask: .close, isEnabled: isOpen),
        // Only a closed one: a merged one can't be reopened, and an open one needn't be.
        forge("forge.reopen", "Reopen", section: 3, action: .reopen, isEnabled: { $0.state == .closed }),
        AppCommand(id: "checks.again", name: "Check Again", place: MenuPlace(spot: .pullRequest),
                   keywords: ["ci", "status", "reload"], isEnabled: { $0.showsChecks && !$0.model.checks.loading }) { context in
            if let pull = context.model.pull { Task { await context.model.loadChecks(pull) } }
        },
        AppCommand(id: "checks.log", name: "Read Check’s Log", place: MenuPlace(spot: .pullRequest),
                   keywords: ["ci", "job", "output"], isEnabled: { context in
                       let checks = context.model.checks
                       return context.showsChecks && checks.selectedRow?.job != nil
                           && checks.selected.map { checks.logs[$0] == nil } == true
                   }) { context in Task { await context.model.readLog() } },
        pullCommand("pull.snooze-later", "For 3 Hours", snooze, key: CommandKey("1", [.command, .option]),
                    keywords: ["snooze", "later", "hide"]) { context, pull in
            Task { await context.model.hold(pull, .later) }
        },
        pullCommand("pull.snooze-tomorrow", "Until Tomorrow", snooze, key: CommandKey("2", [.command, .option]),
                    keywords: ["snooze", "hide"]) { context, pull in
            Task { await context.model.hold(pull, .tomorrow) }
        },
        pullCommand("pull.snooze-monday", "Until Monday", snooze, key: CommandKey("3", [.command, .option]),
                    keywords: ["snooze", "hide", "week"]) { context, pull in
            Task { await context.model.hold(pull, .monday) }
        },
        pullCommand("pull.snooze-until", "Until…", snooze, key: CommandKey("4", [.command, .option]),
                    keywords: ["snooze", "hide", "date", "time"]) { context, pull in
            context.model.lists.choosing = .snooze(pull)
        },
        pullCommand("pull.dismiss", "Dismiss Until Something Happens", MenuPlace(spot: .pullRequest, section: 1),
                    key: CommandKey(key: .delete), keywords: ["hide", "done"], symbol: "checkmark") { context, pull in
            Task { await context.model.hold(pull, nil) }
        },
        pullCommand("pull.stop-reviewing", "Stop Reviewing", MenuPlace(spot: .pullRequest, section: 1),
                    keywords: ["unpick", "picked", "remove", "done"], symbol: "bookmark.slash",
                    isShown: { $0.pull?.picked == true }) { context, pull in
            Task { await context.model.stopReviewing(pull) }
        },
        pullCommand("repo.exclude-day", "For a Day", exclude(), keywords: ["exclude", "repository", "hide"]) {
            context, pull in Task { await context.model.exclude(pull.repo, .day) }
        },
        pullCommand("repo.exclude-week", "For a Week", exclude(), keywords: ["exclude", "repository", "hide"]) {
            context, pull in Task { await context.model.exclude(pull.repo, .week) }
        },
        pullCommand("repo.exclude-month", "For a Month", exclude(), keywords: ["exclude", "repository", "hide"]) {
            context, pull in Task { await context.model.exclude(pull.repo, .month) }
        },
        pullCommand("repo.exclude-good", "For Good", exclude(), keywords: ["exclude", "repository", "hide"]) {
            context, pull in Task { await context.model.exclude(pull.repo, .good) }
        },
        pullCommand("repo.exclude-until", "Until…", exclude(1), keywords: ["exclude", "repository", "hide"]) {
            context, pull in context.model.lists.choosing = .exclude(pull.repo)
        },
        pullCommand("repo.only", "Show Only This Repository", MenuPlace(spot: .pullRequest, section: 2),
                    keywords: ["filter", "limit"], symbol: "line.3.horizontal.decrease") { context, pull in
            Task { await context.model.limit(to: [pull.repo]) }
        },
        AppCommand(id: "repo.every", name: "Show Every Repository", place: MenuPlace(spot: .pullRequest, section: 2),
                   keywords: ["filter", "unlimit"], inRowMenu: true) { context in
            Task { await context.model.limit(to: []) }
        },
    ]

    // MARK: Go

    static let go: [AppCommand] = Place.allCases.enumerated().map { index, place in
        AppCommand(id: "go.\(place.rawValue)", name: place.title, place: MenuPlace(spot: .go),
                   key: CommandKey(Character("\(index + 1)"), [.command, .control]), keywords: ["place", "list"]) {
            $0.model.destination = .place(place)
        }
    } + [
        AppCommand(id: "go.next", name: "Next Pull Request", place: MenuPlace(spot: .go, section: 1),
                   key: CommandKey(key: .downArrow, [.command, .option]), keywords: ["down", "row"]) {
            $0.model.selectAdjacent(1)
        },
        AppCommand(id: "go.previous", name: "Previous Pull Request", place: MenuPlace(spot: .go, section: 1),
                   key: CommandKey(key: .upArrow, [.command, .option]), keywords: ["up", "row"]) {
            $0.model.selectAdjacent(-1)
        },
    ] + goStack + Shell.goCommands + (1...9).map { slot in
        // A slot per ⌃1 to ⌃9, named for the Saved Search in it when it runs, as Red Pen's own `ask.own-1` are.
        let search = { (context: CommandContext) in
            context.model.lists.searches.count >= slot ? context.model.lists.searches[slot - 1] : nil
        }
        return AppCommand(id: "go.search-\(slot)", name: "Saved Search \(slot)", place: MenuPlace(spot: .go, section: 2),
                          key: CommandKey(Character("\(slot)"), [.control]), keywords: ["saved search"],
                          title: { search($0)?.name }, isShown: { search($0) != nil }) { context in
            if let found = search(context) { context.model.destination = .search(found.name) }
        }
    } + [
        AppCommand(id: "lists.save-search", name: "Save Search…", place: MenuPlace(spot: .go, section: 2),
                   key: CommandKey("s", [.command, .option]), keywords: ["filter", "keep"], windowBound: true,
                   isEnabled: { !$0.model.filterText.isEmpty }) { $0.model.lists.savingSearch = true },
        AppCommand(id: "lists.create-trigger", name: "Create Trigger from Search…", place: MenuPlace(spot: .go, section: 2),
                   keywords: ["trigger", "automation", "filter", "rule"], symbol: "bolt", windowBound: true,
                   title: { $0.savedSearch.map { "Create Trigger for “\($0)”…" } },
                   isEnabled: { !$0.model.filterText.isEmpty || $0.savedSearch != nil }) { context in
            if let name = context.savedSearch,
               let saved = context.model.lists.searches.first(where: { $0.name == name }) {
                context.model.triggers.draftName = saved.name
                context.model.triggers.draftQuery = saved.query
            } else {
                context.model.triggers.draftName = nil
                context.model.triggers.draftQuery = context.model.filterText
            }
            context.model.preferences.pane = .triggers
            NSApp.sendAction(Selector(("showSettingsWindow:")), to: nil, from: nil)
        },
        AppCommand(id: "lists.delete-search", name: "Delete Saved Search", place: MenuPlace(spot: .go, section: 2),
                   keywords: ["remove", "filter"], symbol: "trash", windowBound: true,
                   title: { $0.savedSearch.map { "Delete “\($0)”" } },
                   isEnabled: { $0.savedSearch != nil }) { context in
            if let name = context.savedSearch { Task { await context.model.deleteSearch(name) } }
        },
    ] + Tabs.goCommands

    // MARK: Ask

    /// The prompts of `scope`, in the engine's order: the slot `slot` is the `slot`th.
    private static func prompt(_ context: CommandContext, _ scope: PromptScope, _ slot: Int) -> AgentPrompt? {
        let prompts = context.model.agent.prompts.filter { $0.scope == scope }
        return prompts.count >= slot ? prompts[slot - 1] : nil
    }

    static let ask: [AppCommand] = [
        AppCommand(id: "agent.ask", name: "Ask the Agent…", place: MenuPlace(spot: .ask), key: CommandKey("l"),
                   keywords: ["chat", "message", "composer"]) { $0.model.agent.focusComposer() },
        AppCommand(id: "agent.stop", name: "Stop Answering", place: MenuPlace(spot: .ask), key: CommandKey("."),
                   keywords: ["cancel", "agent"]) { context in
            Task { await context.model.agent.stop(context.model.agentTopic) }
        },
        AppCommand(id: "agent.scope", name: "Switch between This Pull Request and All", place: MenuPlace(spot: .ask),
                   key: CommandKey("0", [.command, .option]), keywords: ["agent", "conversation", "queue"]) {
            $0.model.agent.aboutAll.toggle()
        },
        AppCommand(id: "ask.specialists", name: "Review It with Specialists", place: MenuPlace(spot: .ask),
                   keywords: ["agents", "review", "several", "findings"], symbol: "person.3",
                   isEnabled: { $0.pull != nil && $0.model.agent.specialists.canStart }) { context in
            guard let pull = context.pull else { return }
            context.model.agent.shown = true
            Task { await context.model.agent.specialists.start(pull) }
        },
        AppCommand(id: "ask.stop-specialists", name: "Stop the Specialists", place: MenuPlace(spot: .ask),
                   keywords: ["cancel", "agents", "review"], symbol: "stop.circle",
                   isEnabled: { $0.model.agent.specialists.running && !$0.model.agent.specialists.stopping }) {
            $0.model.agent.specialists.stop()
        },
    ] + (1...9).map { slot in
        // The first five about a pull request have ⌃⌥⌘1 to 5, since ⌃⌘ and ⌥⌘ digits are taken.
        AppCommand(id: "ask.pull-\(slot)", name: "Prompt \(slot) about the Pull Request",
                   place: MenuPlace(spot: .ask, section: 1),
                   key: slot <= 5 ? CommandKey(Character("\(slot)"), [.command, .option, .control]) : nil,
                   keywords: ["ask", "agent", "prompt"], title: { prompt($0, .pull, slot)?.name },
                   isShown: { prompt($0, .pull, slot) != nil }) { context in
            if let found = prompt(context, .pull, slot) { context.model.agent.ask(found, pull: context.model.pull) }
        }
    } + (1...9).map { slot in
        AppCommand(id: "ask.all-\(slot)", name: "Prompt \(slot) about All Pull Requests",
                   place: MenuPlace(spot: .ask, section: 2), keywords: ["ask", "agent", "prompt", "queue"],
                   title: { prompt($0, .queue, slot)?.name }, isShown: { prompt($0, .queue, slot) != nil }) { context in
            if let found = prompt(context, .queue, slot) { context.model.agent.ask(found, pull: context.model.pull) }
        }
    }

    /// The headings over the Ask menu's sections of prompts.
    static let headings: [MenuSpot: [Int: String]] = [
        .ask: [1: "About the Selected Pull Request", 2: "About All Pull Requests"],
    ]

    /// The pictures of the submenus, in a row's menu.
    static let submenuSymbols = [
        "On the Forge": "arrow.up.forward.square", "Snooze": "moon.zzz", "Exclude the Repository": "eye.slash",
        "Mark": "tag", "Stack": "square.stack.3d.up",
        "Open With": "arrow.up.forward.app",
    ]

    // MARK: Changes

    private static func noteCommand(
        _ id: String, _ name: String, _ place: MenuPlace, key: CommandKey? = nil, keywords: [String] = [],
        title: @escaping (DiffNote) -> String? = { _ in nil },
        localTitle: ((DiffNote) -> String?)? = nil,
        isEnabled: @escaping (DiffNote) -> Bool = { _ in true },
        isOn: ((DiffNote?) -> Bool)? = nil,
        _ action: NoteAction
    ) -> AppCommand {
        AppCommand(id: id, name: name, place: place, key: key, keywords: keywords + ["note"],
                   title: { context in
                       // Local Changes' notes go to their agent in a Round, not in a review.
                       let local = context.model.showsLocalChanges ? localTitle : nil
                       return context.note.flatMap { (local ?? title)($0) }
                   },
                   isEnabled: { $0.note.map(isEnabled) ?? false },
                   isOn: isOn.map { isOn in { isOn($0.note) } }) { context in
            if let note = context.note { Task { await context.model.perform(action, on: note) } }
        }
    }

    private static func show(_ showing: PullShowing, _ key: CommandKey) -> AppCommand {
        AppCommand(id: "changes.show-\(showing.rawValue)", name: "Show \(showing.title)",
                   place: MenuPlace(spot: .changes), key: key, keywords: ["pull request", "tab"],
                   isEnabled: { $0.pullInList }) { $0.model.reviewing.showing = showing }
    }

    static let changes: [AppCommand] = [
        show(.description, CommandKey("1")),
        show(.changes, CommandKey("2")),
        show(.checks, CommandKey("3")),
        AppCommand(id: "changes.note", name: "Add Note", place: MenuPlace(spot: .changes, section: 1),
                   key: CommandKey("n", [.command, .option]), keywords: ["comment", "line"],
                   isEnabled: { $0.showsChanges }) { $0.model.reviewing.composeRequests += 1 },
        // ⌥⌘R would match, but Read the Lists Again had it first, and the Mac gives a key to one item only.
        noteCommand("changes.resolve", "Resolve Note", MenuPlace(spot: .changes, section: 1),
                    key: CommandKey("e", [.command, .option]), keywords: ["reopen", "done"],
                    title: { $0.resolved ? "Reopen Note" : nil }, .resolve),
        // On an Answer it posts it, as the GPUI app's p does; a reply goes with its note, not in the review.
        noteCommand("changes.promote", "Add to Review", MenuPlace(spot: .changes, section: 1),
                    key: CommandKey("p", [.command, .option]), keywords: ["promote", "post", "answer", "round"],
                    title: { $0.answers != nil ? "Post Reply" : $0.promoted ? "Leave Out of Review" : nil },
                    localTitle: { $0.promoted ? "Leave Out of Round" : "Add to Round" },
                    isEnabled: { $0.kind != .house && !$0.posted && $0.replyTo == nil }, .promote),
    ] + NoteInk.allCases.map { ink in
        noteCommand("changes.ink-\(ink)", ink.title,
                    MenuPlace(spot: .changes, section: 1, submenu: "Ink"),
                    key: CommandKey(ink.digit, [.control, .option]), keywords: ["ink", "kind"],
                    isOn: { $0?.kind == ink }, .ink(ink))
    } + [
        noteCommand("changes.delete-note", "Delete Note", MenuPlace(spot: .changes, section: 1),
                    key: CommandKey(key: .delete, [.command, .option]), keywords: ["remove"], .delete),
    ] + NotesCommands.all + [
        AppCommand(id: "changes.validate", name: "Validate the Comment…", place: MenuPlace(spot: .changes, section: 1),
                   key: CommandKey("v", [.command, .option, .control]), keywords: ["check", "agent", "verdict", "note"],
                   windowBound: true, isEnabled: { context in
                       guard context.model.showsPullChanges, let changes = context.model.changes else { return false }
                       return context.model.agent.validating.canValidate
                           && !ValidateModel.targets(in: changes, file: nil).isEmpty
                   }) { context in
            guard let changes = context.model.changes else { return }
            context.model.agent.validating.ask(in: changes, selected: context.model.reviewing.selectedNote,
                                               file: context.model.reviewing.currentFile)
        },
        AppCommand(id: "changes.viewed", name: "Mark File Viewed", place: MenuPlace(spot: .changes, section: 2),
                   key: CommandKey("v", [.command, .option]), keywords: ["seen", "done", "file"],
                   title: { context in
                       context.targetFile.flatMap { context.model.changes?.viewed.contains($0) == true
                           ? "Mark File Not Viewed" : nil }
                   },
                   isEnabled: { $0.targetFile != nil }) { context in
            if let file = context.targetFile { Task { await context.model.toggleViewed(file) } }
        },
        AppCommand(id: "changes.copy-path", name: "Copy Path", place: MenuPlace(spot: .changes, section: 2),
                   keywords: ["file", "name"], isEnabled: { $0.targetFile != nil }) { context in
            if let file = context.targetFile { copy(file) }
        },
        // In Local Changes or Plan Review it sends a Round to the agent (`Rounds.swift` / `PlanReview.swift`) instead.
        AppCommand(id: "changes.review", name: "Review…", place: MenuPlace(spot: .changes, section: 3),
                   key: CommandKey(key: .return), keywords: ["post", "submit", "approve", "round", "agent", "poll", "plan"],
                   title: { ($0.model.showsLocalChanges || $0.model.showsPlan) ? "Send a Round…" : nil },
                   isEnabled: { $0.pullInList || $0.model.showsPullChanges || $0.model.showsLocalChanges || $0.model.showsPlan }) { context in
            if context.model.showsPlan {
                context.model.openPlanRound()
            } else if context.model.showsLocalChanges {
                context.model.openRound()
            } else {
                context.model.openReview()
            }
        },
    ]
}

/// What commands do outside the model: opening a link, and Settings, which only a view can open.
@MainActor
enum CommandActions {
    /// Set by the window as it opens, from its environment.
    static var openSettings: (() -> Void)?
    /// The main window, whose keys the commands acting on its rows need.
    static weak var window: NSWindow?

    /// Opens a link in its app; a driven run never does, since it would open a browser or Red Pen.
    static func open(_ link: String) {
        if Driver.isDriving {
            FileHandle.standardError.write(Data("would open \(link)\n".utf8))
            return
        }
        if let url = URL(string: link) { NSWorkspace.shared.open(url) }
    }
}

extension AppModel {
    /// Selects the pull request `offset` rows from the selected one, or the first, staying within the lists shown.
    func selectAdjacent(_ offset: Int) {
        let keys = visibleSections.flatMap(\.pulls).map(\.key)
        guard !keys.isEmpty else { return }
        guard let selected = selectedPull, let at = keys.firstIndex(of: selected) else {
            selectedPull = offset > 0 ? keys.first : keys.last
            return
        }
        selectedPull = keys[min(max(at + offset, 0), keys.count - 1)]
    }
}
