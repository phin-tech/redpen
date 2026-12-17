import AppKit

/// The driver's steps for the lists' second part: Accounts' organizations, following, refreshing one Account or one
/// pull request, marks and stacks. Each runs the command a menu item would, or the call a Settings field makes, since
/// a hidden run has no key window for SwiftUI's fields. A Forge is never asked: refreshing keeps a fixture's answer.
///
/// - `lists2-account-fixture <file>`: what refreshing an Account brings (a JSON list of pull requests, as
///   `ffi/fixtures/stack.json`). `lists2-pull-fixture <file|gone>`: what refreshing one pull request brings.
/// - `lists2-refresh-account <n>`: View › Refresh Account's `n`th. `lists2-refresh-pull`: Refresh This Pull Request.
/// - `lists2-mark <word>`: Pull Request › Mark's toggle for a usual mark, or a word of your own as Mark… keeps it.
///   `lists2-marking`: opens Mark…. `lists2-unmark`: Take the Marks Off.
/// - `lists2-follow <owner/name|address>`, `lists2-unfollow <owner/name>`: as Settings › Accounts › Following does,
///   through the first Account. `lists2-follow-selected`: Follow (or Unfollow) the Repository.
/// - `lists2-orgs <words|none>`: the first Account's organizations, as its field keeps them.
/// - `lists2-add-account <github|forgejo|gitea> <host|-> <token>`: Add Account, which a scripted run stops short of
///   the Forge.
/// - `lists2-stack <up|down>`: Go › Up or Down the Stack. `lists2-stack-copy <link|merge>`: the `gh stack` commands.
/// - `lists2-state`: the selected pull request's marks and stack, the follows and what was said, on stderr.
/// - Checks: `lists2-expect-marks <words|none>` (the selected one's, joined by commas), `lists2-expect-stack
///   <words|none>` (its stack said has them), `lists2-expect-follows <n>`, `lists2-expect-orgs <words|none>`,
///   `lists2-expect-said <words>`, `lists2-expect-title <words>` (the selected one's title has them).
extension Driver.Probe {
    func lists2Step(_ word: String, _ rest: String) async -> Bool {
        let triage = model.triage
        switch word {
        case "lists2-account-fixture":
            triage.accountFixture = rest
        case "lists2-pull-fixture":
            triage.pullFixture = rest
        case "lists2-refresh-account":
            await model.preferences.load()
            guard lists2Run("queue.refresh-account-\(rest)") else { return fail("no Account \(rest) to refresh") }
            await whileRefreshing()
        case "lists2-refresh-pull":
            guard lists2Run("pull.refresh") else { return fail("nothing selected to refresh") }
            await whileRefreshing()
        case "lists2-mark":
            guard let pull = model.pull else { return fail("nothing selected to mark") }
            if !lists2Run("mark.\(rest)") { await model.toggleMark(rest, on: pull) }
            await lists2Settle()
        case "lists2-marking":
            guard lists2Run("mark.other") else { return fail("nothing selected to mark") }
            try? await Task.sleep(for: .seconds(0.8))
        case "lists2-unmark":
            guard lists2Run("mark.clear") else { return fail("no marks to take off") }
            await lists2Settle()
        case "lists2-follow":
            if let problem = await model.follow(rest, through: model.preferences.accounts.first?.id) {
                triage.said = problem
            }
        case "lists2-unfollow":
            guard let account = model.preferences.accounts.first else { return fail("no Account") }
            await model.unfollow(rest, through: account.id)
        case "lists2-follow-selected":
            guard lists2Run("repo.follow") else { return fail("nothing selected to follow") }
            await lists2Settle()
        case "lists2-orgs":
            guard let account = model.preferences.accounts.first else { return fail("no Account") }
            await model.setOrgs(rest == "none" ? "" : rest, of: account.id)
        case "lists2-add-account":
            let words = rest.split(separator: " ").map(String.init)
            let forges: [String: ForgeKind] = ["github": .gitHub, "forgejo": .forgejo, "gitea": .gitea]
            guard words.count == 3, let forge = forges[words[0]] else {
                return fail("lists2-add-account <github|forgejo|gitea> <host|-> <token>")
            }
            let said = await model.preferences.add(
                forge: forge, host: words[1] == "-" ? "" : words[1], token: words[2] == "-" ? "" : words[2])
            triage.said = said ?? "added"
        case "lists2-stack":
            guard ["up", "down"].contains(rest), lists2Run("go.stack-\(rest)") else { return fail("no stack \(rest)") }
            try? await Task.sleep(for: .seconds(0.3))
        case "lists2-stack-copy":
            guard lists2Run("stack.\(rest)") else { return fail("can't copy gh stack \(rest)") }
            try? await Task.sleep(for: .seconds(0.3))
        case "lists2-state":
            let pull = model.pull
            say("selected \(pull?.key ?? "none"): marks \(pull?.marks.map(\.word) ?? []), "
                + "stack \(pull?.stack?.said ?? "none"), follows "
                + "\(model.preferences.accounts.flatMap(\.follows)), orgs \(model.preferences.accounts.map(\.orgs)), "
                + "said \(triage.said ?? "nothing"), problems \(model.fetch.problems)")
        case "lists2-expect-marks":
            let marks = model.pull.map { $0.marks.map(\.word).joined(separator: ",") } ?? ""
            let got = marks.isEmpty ? "none" : marks
            check(got == rest, "marks \(got), expected \(rest)")
        case "lists2-expect-stack":
            let said = model.pull?.stack?.said ?? "none"
            check(rest == "none" ? said == "none" : said.contains(rest), "stack \(said), expected \(rest)")
        case "lists2-expect-follows":
            await model.preferences.load()
            let follows = model.preferences.accounts.flatMap(\.follows).count
            check(follows == Int(rest), "\(follows) followed, expected \(rest)")
        case "lists2-expect-orgs":
            await model.preferences.load()
            let orgs = model.preferences.accounts.first?.orgs.joined(separator: " ") ?? ""
            let got = orgs.isEmpty ? "none" : orgs
            check(got == rest, "orgs \(got), expected \(rest)")
        case "lists2-expect-said":
            let said = triage.said ?? "nothing"
            check(said.contains(rest), "said \(said), expected \(rest)")
        case "lists2-expect-title":
            let title = model.pull?.title ?? "none"
            check(title.contains(rest), "title \(title), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    /// Runs the command `id` as its menu item would, if it can run now.
    private func lists2Run(_ id: String) -> Bool {
        guard let command = AppCommands.command(id) else { return false }
        let context = CommandContext(model: model)
        guard command.available(in: context) else { return false }
        command.perform(in: context)
        return true
    }

    private func whileRefreshing() async {
        try? await Task.sleep(for: .milliseconds(200))
        for _ in 0..<100 where model.fetch.refreshing { try? await Task.sleep(for: .milliseconds(50)) }
        try? await Task.sleep(for: .milliseconds(300))
    }

    private func lists2Settle() async {
        try? await Task.sleep(for: .milliseconds(500))
    }
}
