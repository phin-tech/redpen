import AppKit
import SwiftUI

/// What the lists' second part keeps: your marks, stacks, the repositories followed, and refreshing one Account or one
/// pull request. The core says which marks a pull request has and which stack it's in, on its row; this asks it to
/// change them and says what came of it.
@MainActor @Observable
final class TriageState {
    /// The pull request Mark… is asking a word for.
    var marking: PullRow?
    /// The marks there are to choose from: the usual ones, then your own words in use.
    var offered: [PullMark] = []
    /// What the last refresh of one, a copied `gh stack` command or a follow came to, in the window's subtitle a while.
    var said: String?
    @ObservationIgnored private var saying: Task<Void, Never>?
    /// A scripted run's stand-ins for a Forge's answer (`DriverLists2.swift`): what refreshing one pull request brings
    /// (a fixture file, or `gone` for merged or closed), and what refreshing one Account brings.
    var pullFixture: String?
    var accountFixture: String?

    func say(_ words: String) {
        said = words
        saying?.cancel()
        saying = Task { [weak self] in
            try? await Task.sleep(for: .seconds(6))
            if !Task.isCancelled { self?.said = nil }
        }
    }
}

extension PullRow {
    /// The Account its key says it's under (`account:owner/name#number`).
    var accountID: Int64? { key.split(separator: ":", maxSplits: 1).first.flatMap { Int64($0) } }

    func has(mark word: String) -> Bool { marks.contains { $0.word == word } }
}

extension AppModel {
    // MARK: Refreshing one

    /// Asks the Forge for `pull` as it is now and keeps it, or lets it go once it's merged or closed. A scripted run
    /// asks nothing, and keeps a fixture's answer instead, if a step gave one.
    func refreshOne(_ pull: PullRow) async {
        guard let engine, !fetch.refreshing else { return }
        let name = "\(pull.repo)#\(pull.number)"
        let fixture = triage.pullFixture
        if Driver.refusesForge && fixture == nil {
            triage.say("A driven run never asks the Forge, so \(name) was left as it was.")
            return
        }
        fetch.refreshing = true
        fetch.line = "Asking about \(name)…"
        defer {
            fetch.refreshing = false
            fetch.line = nil
        }
        do {
            let said: String
            if let fixture, Driver.refusesForge {
                let json = fixture == "gone" ? nil : try String(contentsOfFile: fixture, encoding: .utf8)
                said = try await engine.keepFetchedPull(pull.key, json)
            } else {
                said = try await engine.fetchPullAgain(pull.key)
            }
            triage.say(said)
        } catch {
            fetch.problems = ["\(name): \(said(error))"]
        }
        await reload()
    }

    /// Fetches one Account's pull requests and keeps them, the others' staying as they were. A scripted run keeps a
    /// fixture's pull requests as that Account's instead, if a step gave some.
    func refreshAccount(_ account: AccountRow) async {
        guard let engine, !fetch.refreshing else { return }
        let fixture = triage.accountFixture
        if Driver.refusesForge && fixture == nil {
            triage.say("A driven run never asks the Forge, so \(account.login) @ \(account.host) wasn’t refreshed.")
            return
        }
        fetch.refreshing = true
        fetch.line = nil
        defer {
            fetch.refreshing = false
            fetch.line = nil
        }
        do {
            let refreshed: Refreshed
            if let fixture, Driver.refusesForge {
                refreshed = try await engine.keepFetched(account.id, try String(contentsOfFile: fixture, encoding: .utf8))
            } else {
                refreshed = try await engine.refreshAccount(
                    account.id, ProgressRelay { [weak self] line in self?.fetch.line = line })
            }
            fetch.problems = refreshed.errors
            if refreshed.errors.isEmpty {
                triage.say("\(account.login) @ \(account.host): \(refreshed.fetched) pull requests.")
            }
        } catch {
            fetch.problems = ["\(account.login)@\(account.host): \(said(error))"]
        }
        await reload()
        await triggers.processPending(model: self)
    }

    /// Fetches again after what an Account brings changed: all of them, or in a scripted run, only reads the lists.
    func accountsChanged() async {
        await preferences.load()
        await refresh()
    }

    // MARK: Following

    /// The Account a pull request came through, as Settings lists it.
    func account(of pull: PullRow) -> AccountRow? {
        preferences.accounts.first { $0.id == pull.accountID }
    }

    /// Whether `pull`'s repository is followed through its Account.
    func follows(_ pull: PullRow) -> Bool {
        account(of: pull)?.follows.contains { $0.caseInsensitiveCompare(pull.repo) == .orderedSame } ?? false
    }

    /// Follows the repository typed through the Account on its host, or `account`; gives why it couldn't, or nil.
    @discardableResult
    func follow(_ typed: String, through account: Int64?) async -> String? {
        guard let engine else { return "No data to keep it in." }
        do {
            let followed = try await engine.follow(typed, account)
            triage.say("Following \(followed.repo).")
            await accountsChanged()
            return nil
        } catch {
            return said(error)
        }
    }

    func unfollow(_ repo: String, through account: Int64) async {
        guard let engine else { return }
        do {
            try await engine.unfollow(account, repo)
            triage.say("Stopped following \(repo).")
            await accountsChanged()
        } catch {
            preferences.error = said(error)
        }
    }

    /// Keeps an Account to the organizations typed, then fetches what that brings.
    func setOrgs(_ typed: String, of account: Int64) async {
        guard let engine else { return }
        do {
            let orgs = try await engine.setOrgs(account, typed)
            triage.say(orgs.isEmpty ? "Bringing pull requests from every organization."
                : "Bringing pull requests from \(orgs.joined(separator: ", ")) only.")
            await accountsChanged()
        } catch {
            preferences.error = said(error)
        }
    }

    // MARK: Marks

    /// Puts `mark` on `pull`, or takes it off if it's on; Undo does the other.
    func toggleMark(_ mark: String, on pull: PullRow) async {
        guard let engine else { return }
        do {
            let on = try await engine.toggleMark(pull.key, mark)
            registerToggle(mark, on: pull, wasOn: on)
            await reload()
        } catch {
            triage.say(said(error))
        }
    }

    private func registerToggle(_ mark: String, on pull: PullRow, wasOn: Bool) {
        // Toggling again is its own inverse, so undo and redo are the same.
        let toggle: @MainActor (AppModel) async -> Void = { model in
            _ = try? await model.engine?.toggleMark(pull.key, mark)
            await model.reload()
        }
        registerUndo(wasOn ? "Mark" : "Take the Mark Off", undo: toggle, redo: toggle)
    }

    /// Takes every mark off `pull`; Undo puts them back.
    func unmarkAll(_ pull: PullRow) async {
        guard let engine else { return }
        do {
            let had = try await engine.unmarkAll(pull.key)
            registerUnmark(pull, had: had)
            await reload()
        } catch {
            triage.say(said(error))
        }
    }

    private func registerUnmark(_ pull: PullRow, had: [String]) {
        registerUndo(
            "Take the Marks Off",
            undo: { model in
                try? await model.engine?.putMarks(pull.key, had)
                await model.reload()
            },
            redo: { model in
                _ = try? await model.engine?.unmarkAll(pull.key)
                await model.reload()
            })
    }

    /// Opens Mark… on `pull`, with the marks there are to choose from.
    func askMark(_ pull: PullRow) async {
        triage.offered = (try? await engine?.marksOffered()) ?? []
        triage.marking = pull
    }

    // MARK: Stacks

    /// The pull request `offset` places up (toward the top) or down `pull`'s stack, if it's in the lists.
    func stackNeighbour(of pull: PullRow, _ offset: Int) -> PullRow? {
        guard let stack = pull.stack else { return nil }
        let at = Int(stack.position) - 1 + offset
        guard stack.keys.indices.contains(at), !stack.merged.contains(stack.numbers[at]) else { return nil }
        let key = stack.keys[at]
        return sections.lazy.flatMap(\.pulls).first { $0.key == key }
    }

    /// Selects `pull`, showing every list if the one shown hasn't it.
    func go(to pull: PullRow) {
        if !visibleSections.contains(where: { $0.pulls.contains { $0.key == pull.key } }) {
            destination = .place(.everything)
        }
        selectedPull = pull.key
    }

    /// Copies the `gh stack` command for `pull`'s stack, to run in a clone: `link`, or `merge` up to it.
    func copyStackCommand(_ pull: PullRow, merge: Bool) async {
        guard let engine else { return }
        do {
            let command = try await engine.stackCommand(pull.key, merge)
            DiffPasteboard.put(command)
            triage.say("Copied “\(command)”: run it in a clone of \(pull.repo).")
        } catch {
            triage.say(said(error))
        }
    }
}

extension Engine {
    /// A read from the Forge, for Refresh This Pull Request; never in a scripted run.
    @concurrent func fetchPullAgain(_ key: String) async throws -> String {
        try core.refreshPull(key: key)
    }

    @concurrent func keepFetchedPull(_ key: String, _ json: String?) async throws -> String {
        try core.keepFetchedPull(key: key, pull: json)
    }

    /// A read from the Forge, for one Account; never in a scripted run.
    @concurrent func refreshAccount(_ id: Int64, _ progress: ProgressRelay) async throws -> Refreshed {
        try core.refreshAccount(account: id, progress: progress)
    }

    @concurrent func keepFetched(_ id: Int64, _ json: String) async throws -> Refreshed {
        try core.keepFetched(account: id, pulls: json)
    }

    @concurrent func follow(_ typed: String, _ account: Int64?) async throws -> FollowRow {
        try core.followRepository(typed: typed, account: account)
    }

    @concurrent func unfollow(_ account: Int64, _ repo: String) async throws {
        try core.unfollowRepository(account: account, repo: repo)
    }

    @concurrent func setOrgs(_ account: Int64, _ typed: String) async throws -> [String] {
        try core.setAccountOrgs(account: account, typed: typed)
    }

    @concurrent func checkAccount(_ forge: ForgeKind, _ host: String, _ token: String) async throws -> String {
        try core.checkAccount(forge: forge, host: host, token: token)
    }

    @concurrent func toggleMark(_ key: String, _ mark: String) async throws -> Bool {
        try core.toggleMark(key: key, mark: mark)
    }

    @concurrent func unmarkAll(_ key: String) async throws -> [String] {
        try core.unmarkAll(key: key)
    }

    @concurrent func putMarks(_ key: String, _ marks: [String]) async throws {
        try core.putMarks(key: key, marks: marks)
    }

    @concurrent func marksOffered() async throws -> [PullMark] {
        try core.marksOffered()
    }

    @concurrent func stackCommand(_ key: String, _ merge: Bool) async throws -> String {
        try core.stackCommand(key: key, merge: merge)
    }
}

// MARK: Commands

extension AppCommands {
    /// The usual marks, as the core's `MARKS` has them, each a toggle in Pull Request › Mark.
    static let usualMarks: [(String, String)] = [
        ("waiting-for-author", "Waiting for Author"), ("waiting-on-review", "Waiting on Review"),
        ("blocked", "Blocked"), ("needs-testing", "Needs Testing"), ("reviewed", "Reviewed"),
    ]

    private static func onPull(
        _ id: String, _ name: String, _ place: MenuPlace, key: CommandKey? = nil, keywords: [String] = [],
        symbol: String? = nil, title: @escaping (CommandContext, PullRow) -> String? = { _, _ in nil },
        isEnabled: @escaping (CommandContext, PullRow) -> Bool = { _, _ in true },
        isOn: ((PullRow) -> Bool)? = nil,
        _ run: @escaping (CommandContext, PullRow) -> Void
    ) -> AppCommand {
        AppCommand(id: id, name: name, place: place, key: key, keywords: keywords, inRowMenu: true, symbol: symbol,
                   title: { context in context.pull.flatMap { title(context, $0) } },
                   isEnabled: { context in context.pull.map { isEnabled(context, $0) } ?? false },
                   isOn: isOn.map { isOn in { $0.pull.map(isOn) ?? false } }) { context in
            if let pull = context.pull { run(context, pull) }
        }
    }

    private static let mark = MenuPlace(spot: .pullRequest, section: 4, submenu: "Mark")
    private static let stack = MenuPlace(spot: .pullRequest, section: 5, submenu: "Stack")

    /// The Pull Request menu's commands of this part, after its others: refreshing it, following its repository, its
    /// marks and its stack.
    static let pullRequestTriage: [AppCommand] = [
        onPull("pull.refresh", "Refresh This Pull Request", MenuPlace(spot: .pullRequest, section: 3),
               key: CommandKey("r", [.command, .shift]), keywords: ["fetch", "update", "forge"],
               symbol: "arrow.clockwise", isEnabled: { context, _ in !context.model.fetch.refreshing }) { context, pull in
            Task { await context.model.refreshOne(pull) }
        },
        onPull("repo.follow", "Follow the Repository", MenuPlace(spot: .pullRequest, section: 3),
               keywords: ["following", "watch", "repository"], symbol: "star",
               title: { context, pull in context.model.follows(pull) ? "Unfollow the Repository" : nil },
               isEnabled: { context, pull in context.model.account(of: pull) != nil }) { context, pull in
            let followed = context.model.follows(pull)
            Task {
                if followed, let account = pull.accountID {
                    await context.model.unfollow(pull.repo, through: account)
                } else {
                    await context.model.follow(pull.repo, through: pull.accountID)
                }
            }
        },
    ] + usualMarks.map { word, name in
        onPull("mark.\(word)", name, mark, keywords: ["mark", "tag", word],
               isOn: { $0.has(mark: word) }) { context, pull in
            Task { await context.model.toggleMark(word, on: pull) }
        }
    } + [
        onPull("mark.other", "Mark…", MenuPlace(spot: .pullRequest, section: 4, submenu: "Mark", subsection: 1),
               key: CommandKey("m", [.command, .control]), keywords: ["mark", "tag", "word", "label"]) { context, pull in
            Task { await context.model.askMark(pull) }
        },
        onPull("mark.clear", "Take the Marks Off",
               MenuPlace(spot: .pullRequest, section: 4, submenu: "Mark", subsection: 1),
               keywords: ["unmark", "tag", "remove"], isEnabled: { _, pull in !pull.marks.isEmpty }) { context, pull in
            Task { await context.model.unmarkAll(pull) }
        },
        onPull("stack.open", "Open the Stack on GitHub", stack, keywords: ["gh stack", "web", "browser"],
               isEnabled: { _, pull in pull.stack?.githubUrl != nil }) { _, pull in
            if let url = pull.stack?.githubUrl { CommandActions.open(url) }
        },
        onPull("stack.link", "Copy gh stack link for the Stack", stack, keywords: ["gh stack", "command", "copy"],
               isEnabled: { _, pull in pull.stack != nil }) { context, pull in
            Task { await context.model.copyStackCommand(pull, merge: false) }
        },
        onPull("stack.merge", "Copy gh stack merge up to Here", stack, keywords: ["gh stack", "command", "copy"],
               isEnabled: { _, pull in pull.stack?.githubNumber != nil }) { context, pull in
            Task { await context.model.copyStackCommand(pull, merge: true) }
        },
    ]

    /// Go › Up the Stack and Down the Stack, beside Next and Previous Pull Request.
    static let goStack: [AppCommand] = [(1, "up", "Up the Stack", KeyEquivalent.upArrow),
                                        (-1, "down", "Down the Stack", KeyEquivalent.downArrow)].map {
        offset, word, name, arrow in
        AppCommand(id: "go.stack-\(word)", name: name, place: MenuPlace(spot: .go, section: 1),
                   key: CommandKey(key: arrow, [.command, .option, .shift]), keywords: ["stack", "stacked", word],
                   isEnabled: { context in
                       context.model.pull.flatMap { context.model.stackNeighbour(of: $0, offset) } != nil
                   }) { context in
            if let pull = context.model.pull, let next = context.model.stackNeighbour(of: pull, offset) {
                context.model.go(to: next)
            }
        }
    }

    /// View › Refresh Account, a slot for each of the first nine Accounts, named for it.
    static let refreshAccounts: [AppCommand] = (1...9).map { slot in
        let account = { (context: CommandContext) in
            context.model.preferences.accounts.count >= slot ? context.model.preferences.accounts[slot - 1] : nil
        }
        return AppCommand(id: "queue.refresh-account-\(slot)", name: "Account \(slot)",
                          place: MenuPlace(spot: .viewTop, submenu: "Refresh Account"),
                          keywords: ["refresh", "fetch", "account", "forge"],
                          title: { account($0).map { "\($0.login) @ \($0.host)" } },
                          isShown: { account($0) != nil },
                          isEnabled: { !$0.model.fetch.refreshing }) { context in
            if let found = account(context) { Task { await context.model.refreshAccount(found) } }
        }
    }
}
