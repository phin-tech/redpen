import SwiftUI

/// What the lists are narrowed to and how, past the Place: the search field's tokens, the Saved Searches, and the
/// sheets that ask for a time. What a filter means is the core's; this only puts its words together.
@MainActor @Observable
final class ListsModel {
    /// The filters typed into the search field, each a token.
    var tokens: [FilterToken] = []
    /// The lists as the filter leaves them, for the filter text `shownFor`; none with no filter.
    var shown: [QueueSection]?
    var shownFor = ""
    /// What the search field offers as it's typed in.
    var suggestions: [FilterSuggestion] = []
    var searches: [SavedSearchRow] = []
    var groupByRepo = false
    var savingSearch = false
    /// A Snooze or an Exclude waiting for its time to be chosen.
    var choosing: UntilChoice?
}

/// What a time is being chosen for.
enum UntilChoice: Identifiable {
    case snooze(PullRow)
    case exclude(String)

    var id: String {
        switch self {
        case .snooze(let pull): "snooze \(pull.key)"
        case .exclude(let repo): "exclude \(repo)"
        }
    }
}

extension FilterToken: Identifiable {
    public var id: String { text }
}

extension QueueSection {
    /// A section's own name: a list, and the heading it's grouped under.
    var sectionID: String { "\(title)/\(group ?? "")" }
}

extension AppModel {
    /// The Saved Search shown, if one is.
    var savedSearch: SavedSearchRow? {
        guard case .search(let name) = destination else { return nil }
        return lists.searches.first { $0.name == name }
    }

    /// Everything narrowing the lists, as the core reads it: the Saved Search's filter, the tokens, then the words
    /// still being typed.
    var filterText: String {
        var parts = [savedSearch?.query ?? ""] + lists.tokens.map(\.text)
        parts.append(search.trimmingCharacters(in: .whitespaces))
        return parts.filter { !$0.isEmpty }.joined(separator: " ")
    }

    /// The search field's own filter, which Save Search… keeps.
    var fieldFilter: String {
        (lists.tokens.map(\.text) + [search.trimmingCharacters(in: .whitespaces)])
            .filter { !$0.isEmpty }.joined(separator: " ")
    }

    var listTitle: String { savedSearch?.name ?? place.title }

    /// Reads the lists again as the filter leaves them. An answer for a filter since changed is dropped.
    func refreshShown() async {
        let filter = filterText
        guard !filter.isEmpty else {
            lists.shown = nil
            lists.shownFor = ""
            return
        }
        guard let engine else { return }
        do {
            let shown = try await engine.lists(filter)
            guard filter == filterText else { return }
            lists.shown = shown
            lists.shownFor = filter
        } catch {
            self.error = "\(error)"
        }
    }

    /// What goes with the lists each time they're read: what the filter shows, the Saved Searches' counts and the
    /// suggestions.
    func readListsExtras() async {
        await refreshShown()
        guard let engine else { return }
        lists.searches = (try? await engine.savedSearches()) ?? []
        lists.suggestions = (try? await engine.suggestions()) ?? []
        lists.groupByRepo = await engine.groupsByRepo()
    }

    /// Turns each whole filter typed into the search field (`repo:x `, followed by a space or Return) into a token, as
    /// the GPUI app's filter bar makes a pill. `all` takes the last word too, as Return does.
    func absorbTokens(all: Bool = false) {
        guard all || search.last?.isWhitespace == true else { return }
        let read = readFilter(text: search)
        guard !read.tokens.isEmpty else { return }
        let new = read.tokens.filter { token in !lists.tokens.contains { $0.text == token.text } }
        lists.tokens.append(contentsOf: new)
        search = read.text.isEmpty ? "" : read.text + " "
    }

    /// After a suggestion is chosen as a token, the word it was chosen for is taken out of the field.
    func tokensChanged(from old: [FilterToken]) {
        guard lists.tokens.count > old.count else { return }
        var words = search.split(separator: " ", omittingEmptySubsequences: false)
        if let last = words.last, !last.isEmpty { words.removeLast() }
        search = words.joined(separator: " ")
    }

    /// What the search field offers for the word being typed: values of its key (`repo:we`), or anything whose value
    /// or name has the word.
    var suggested: [FilterSuggestion] {
        guard let word = search.split(separator: " ").last.map(String.init), search.last?.isWhitespace != true
        else { return [] }
        let negated = word.hasPrefix("-")
        let typed = negated ? String(word.dropFirst()) : word
        let parts = typed.split(separator: ":", maxSplits: 1).map(String.init)
        let matches: [FilterSuggestion]
        if parts.count == 2 || typed.hasSuffix(":") {
            let key = parts[0].lowercased()
            let value = parts.count == 2 ? parts[1] : ""
            matches = lists.suggestions.filter {
                $0.key == key && (value.isEmpty || $0.value.localizedCaseInsensitiveContains(value)
                    || $0.label.localizedCaseInsensitiveContains(value))
            }
        } else {
            guard typed.count >= 2 else { return [] }
            matches = lists.suggestions.filter {
                ["repo", "org", "author", "label", "topic", "mark"].contains($0.key)
                    && ($0.value.localizedCaseInsensitiveContains(typed)
                        || $0.label.localizedCaseInsensitiveContains(typed))
            }
        }
        return matches.prefix(12).map {
            negated ? FilterSuggestion(key: $0.key, value: $0.value, label: $0.label, text: "-\($0.text)") : $0
        }
    }

    // MARK: Saved Searches

    func saveSearch(named name: String) async {
        guard let engine else { return }
        let query = filterText
        do {
            try await engine.saveSearch(name, query)
            lists.tokens = []
            search = ""
            lists.searches = try await engine.savedSearches()
            destination = .search(name.trimmingCharacters(in: .whitespaces))
            // Saved again under a name it had in another case, it's listed under that one.
            if savedSearch == nil, let kept = lists.searches.first(where: {
                $0.name.caseInsensitiveCompare(name.trimmingCharacters(in: .whitespaces)) == .orderedSame
            }) {
                destination = .search(kept.name)
            }
            await refreshShown()
        } catch {
            self.error = "\(error)"
        }
    }

    func deleteSearch(_ name: String) async {
        guard let engine else { return }
        do {
            try await engine.deleteSearch(name)
            if destination == .search(name) { destination = .place(.everything) }
            lists.searches = try await engine.savedSearches()
        } catch {
            self.error = "\(error)"
        }
    }

    func setGroupByRepo(_ grouped: Bool) async {
        guard let engine else { return }
        do {
            try await engine.setGroupByRepo(grouped)
            lists.groupByRepo = grouped
            await reload()
        } catch {
            self.error = "\(error)"
        }
    }

    // MARK: Excluding and limiting repositories

    /// Keeps `repo` out of the lists for `span`. Undo puts back how it was, excluded for another time or not at all.
    func exclude(_ repo: String, _ span: ExcludeSpan) async {
        guard let engine else { return }
        do {
            let before = try await engine.exclude(repo, span)
            registerExclusion(repo, back: before.map { .some($0.until) } ?? .none, forth: span, undoing: true)
            await listsChanged()
        } catch {
            self.error = "\(error)"
        }
    }

    /// Registers the Undo (or Redo) of an Exclude: `back` is how `repo` was before it, none for not excluded or the
    /// time it ended (none for good), and `forth` the Exclude itself. As with a hold, the inverse is registered before
    /// its own work starts, while the undo manager is still undoing or redoing.
    private func registerExclusion(_ repo: String, back: Int64??, forth: ExcludeSpan, undoing: Bool) {
        undoManager?.registerUndo(withTarget: self) { model in
            model.registerExclusion(repo, back: back, forth: forth, undoing: !undoing)
            Task { @MainActor in
                guard let engine = model.engine else { return }
                do {
                    if !undoing {
                        _ = try await engine.exclude(repo, forth)
                    } else if case .some(let until) = back {
                        _ = try await engine.exclude(repo, until.map { .until(at: $0) } ?? .good)
                    } else {
                        try await engine.include(repo)
                    }
                    await model.listsChanged()
                } catch {
                    model.error = "\(error)"
                }
            }
        }
        undoManager?.setActionName("Exclude \(repo)")
    }

    /// Shows only `repos`' pull requests, or with none every repository's. Undo puts the last limit back.
    func limit(to repos: [String]) async {
        guard let engine else { return }
        do {
            let before = try await engine.limit(repos)
            registerLimit(before, then: repos)
            await listsChanged()
        } catch {
            self.error = "\(error)"
        }
    }

    /// Registers going back to the limit `back`, whose own Undo goes on to `then`.
    private func registerLimit(_ back: [String], then: [String]) {
        undoManager?.registerUndo(withTarget: self) { model in
            model.registerLimit(then, then: back)
            Task { @MainActor in
                do {
                    _ = try await model.engine?.limit(back)
                    await model.listsChanged()
                } catch {
                    model.error = "\(error)"
                }
            }
        }
        undoManager?.setActionName(then.isEmpty ? "Show Every Repository" : "Show Only This Repository")
    }

    /// The lists, and Settings' list of excluded repositories, read again.
    private func listsChanged() async {
        await reload()
        await preferences.load()
    }
}

extension Engine {
    @concurrent func lists(_ filter: String) async throws -> [QueueSection] {
        try core.loadLists(filter: filter)
    }

    @concurrent func suggestions() async throws -> [FilterSuggestion] {
        try core.filterSuggestions()
    }

    @concurrent func savedSearches() async throws -> [SavedSearchRow] {
        try core.savedSearches()
    }

    @concurrent func saveSearch(_ name: String, _ query: String) async throws {
        try core.saveSearch(name: name, query: query)
    }

    @concurrent func deleteSearch(_ name: String) async throws {
        try core.deleteSearch(name: name)
    }

    @concurrent func groupsByRepo() async -> Bool {
        core.groupsByRepo()
    }

    @concurrent func setGroupByRepo(_ grouped: Bool) async throws {
        try core.setGroupByRepo(grouped: grouped)
    }

    @concurrent func exclude(_ repo: String, _ span: ExcludeSpan) async throws -> ExcludedRepo? {
        try core.excludeRepository(repo: repo, span: span)
    }

    @concurrent func limit(_ repos: [String]) async throws -> [String] {
        try core.limitToRepositories(repos: repos)
    }
}
