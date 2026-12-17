import AppKit

/// The driver's steps for the lists: the filter, Saved Searches, Snooze until a time, and keeping repositories out.
/// Typing into the search field is SwiftUI's key handling, which a hidden run hasn't, so `lists-type` sets the field's
/// text as typing does and the model turns whole filters into tokens as the field's `onChange` does.
///
/// - `lists-type <text>`: the search field's text (a filter is a token once a space follows it; end with `\s`).
///   `lists-return`: as Return in the field. `lists-clear`: no tokens or text, and Everything shown.
/// - `lists-save <name>`: Save Search… with that name. `lists-delete <name>`. `lists-search <name>`: shows it.
///   `lists-saving`: opens the Save Search sheet.
/// - `lists-snooze <typed time>`: the selected pull request, until a time typed as the sheet reads it.
///   `lists-snoozing`: opens the Snooze sheet on it. `lists-excluding`: the Exclude sheet on its repository.
/// - `lists-exclude <day|week|month|good>`: the selected pull request's repository. `lists-only`: only its
///   repository. `lists-every`: every repository again. `lists-group <on|off>`: View › Group by Repository.
/// - `lists-state`: the filter, tokens, sections and Saved Searches, on stderr.
/// - Checks: `lists-expect-tokens <n>`, `lists-expect-text <text|empty>`, `lists-expect-sections <n>`,
///   `lists-expect-searches <n>`, `lists-expect-count <name> <n>`, `lists-expect-title <title>`,
///   `lists-expect-suggested <n>` (for the word being typed).
extension Driver.Probe {
    func listsStep(_ word: String, _ rest: String) async -> Bool {
        let lists = model.lists
        switch word {
        case "lists-type":
            model.search = rest.replacingOccurrences(of: "\\s", with: " ")
            model.absorbTokens()
            await settle()
        case "lists-return":
            model.absorbTokens(all: true)
            await settle()
        case "lists-clear":
            lists.tokens = []
            model.search = ""
            model.destination = .place(.everything)
            await settle()
        case "lists-save":
            await model.saveSearch(named: rest)
            await settle()
        case "lists-saving":
            lists.savingSearch = true
            try? await Task.sleep(for: .seconds(0.8))
        case "lists-delete":
            await model.deleteSearch(rest)
            await settle()
        case "lists-search":
            guard lists.searches.contains(where: { $0.name == rest }) else { return fail("no saved search \(rest)") }
            model.destination = .search(rest)
            await settle()
        case "lists-snooze":
            guard let pull = model.pull else { return fail("nothing selected to snooze") }
            guard let at = readWhen(text: rest) else { return fail("\(rest) isn't a time to come") }
            await model.hold(pull, .at(until: at))
        case "lists-snoozing", "lists-excluding":
            guard let pull = model.pull else { return fail("nothing selected") }
            lists.choosing = word == "lists-snoozing" ? .snooze(pull) : .exclude(pull.repo)
            try? await Task.sleep(for: .seconds(0.8))
        case "lists-exclude":
            guard let pull = model.pull else { return fail("nothing selected") }
            let span: ExcludeSpan? = switch rest {
            case "day": .day
            case "week": .week
            case "month": .month
            case "good": .good
            default: nil
            }
            guard let span else { return fail("exclude for day, week, month or good") }
            await model.exclude(pull.repo, span)
        case "lists-only":
            guard let pull = model.pull else { return fail("nothing selected") }
            await model.limit(to: [pull.repo])
        case "lists-every":
            await model.limit(to: [])
        case "lists-group":
            await model.setGroupByRepo(rest == "on")
            await settle()
        case "lists-state":
            say("filter \(model.filterText.debugDescription), tokens \(lists.tokens.map(\.text)), "
                + "text \(model.search.debugDescription), title \(model.listTitle)")
            for section in model.visibleSections {
                say("  \(section.title)\(section.group.map { " / \($0)" } ?? ""): \(section.pulls.count)")
            }
            for search in lists.searches { say("  saved \(search.name) = \(search.query): \(search.count)") }
        case "lists-expect-tokens":
            check(lists.tokens.count == Int(rest), "\(lists.tokens.count) tokens, expected \(rest)")
        case "lists-expect-text":
            let text = model.search.isEmpty ? "empty" : model.search
            check(text == rest, "text \(text.debugDescription), expected \(rest)")
        case "lists-expect-sections":
            let sections = model.visibleSections.count
            check(sections == Int(rest), "\(sections) sections, expected \(rest)")
        case "lists-expect-searches":
            check(lists.searches.count == Int(rest), "\(lists.searches.count) saved searches, expected \(rest)")
        case "lists-expect-count":
            // The count is the last word, so a name may have spaces.
            guard let space = rest.lastIndex(of: " ") else { return fail("lists-expect-count wants a name and a count") }
            let name = String(rest[..<space]), wanted = String(rest[rest.index(after: space)...])
            let count = lists.searches.first { $0.name == name }.map { "\($0.count)" } ?? "none"
            check(count == wanted, "\(name) finds \(count), expected \(wanted)")
        case "lists-expect-title":
            check(model.listTitle == rest, "title \(model.listTitle), expected \(rest)")
        case "lists-expect-suggested":
            check(model.suggested.count == Int(rest), "\(model.suggested.count) suggested "
                + "(\(model.suggested.map(\.text))), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    /// Until the lists shown are those the filter asks for.
    private func settle() async {
        for _ in 0..<100 {
            let filter = model.filterText
            if filter.isEmpty ? model.lists.shown == nil : model.lists.shownFor == filter { break }
            try? await Task.sleep(for: .milliseconds(50))
        }
        try? await Task.sleep(for: .milliseconds(200))
    }
}
