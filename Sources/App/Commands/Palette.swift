import SwiftUI

/// One line of the command palette: a command to run, or with `#`, a pull request to go to.
struct PaletteItem: Identifiable {
    enum Target {
        case command(AppCommand)
        case pull(String)
    }

    let id: String
    let title: String
    /// Where it is: a command's menu, a pull request's repository and list.
    let detail: String
    let key: String?
    let target: Target
}

/// The command palette's state, kept apart from its view so a driven run can type in it and run what it offers.
@MainActor @Observable
final class PaletteModel {
    var shown = false
    var query = "" {
        didSet { selection = 0 }
    }
    /// The line chosen, an index into `items`.
    var selection = 0

    func open(_ query: String = "") {
        self.query = query
        selection = 0
        shown = true
        // The field takes the keys only once it has appeared, and not always then. Until it does, the diff, which
        // reads its own keys, would still have them and run its commands.
        CommandActions.window?.makeFirstResponder(nil)
    }

    func close() {
        shown = false
    }

    /// What's offered for the query: pull requests after `#`, else every command that can run now, those run lately
    /// first.
    func items(_ model: AppModel) -> [PaletteItem] {
        let typed = query.trimmingCharacters(in: .whitespaces)
        if typed.hasPrefix("#") { return pulls(model, String(typed.dropFirst())) }
        let context = CommandContext(model: model, fromPalette: true)
        let recent = CommandHistory.shared.recent
        let scored = AppCommands.all.enumerated().compactMap { order, command -> (PaletteItem, Int, Int)? in
            guard command.id != "app.palette", command.available(in: context) else { return nil }
            let title = command.title(in: context)
            let rank = recent.firstIndex(of: command.id) ?? Int.max
            var score = 0
            if !typed.isEmpty {
                // The title counts most; a keyword or the menu's name finds a command it doesn't name.
                if let titled = Fuzzy.score(typed, in: title) {
                    score = titled + 50
                } else if let other = ([command.path] + command.keywords).compactMap({ Fuzzy.score(typed, in: $0) }).max() {
                    score = other
                } else {
                    return nil
                }
            }
            let item = PaletteItem(id: command.id, title: title, detail: command.path, key: command.key?.symbol,
                                   target: .command(command))
            return (item, score, rank == .max ? Int.max - (AppCommands.all.count - order) : rank)
        }
        // Best match first; among equals, the one run last, then menu order.
        return scored.sorted { a, b in a.1 != b.1 ? a.1 > b.1 : a.2 < b.2 }.map(\.0)
    }

    /// The pull requests in the lists, each once, as the GPUI app's palette lists them after `#`.
    private func pulls(_ model: AppModel, _ typed: String) -> [PaletteItem] {
        var seen = Set<String>()
        let words = typed.trimmingCharacters(in: .whitespaces)
        return model.sections.flatMap { section in
            section.pulls.compactMap { pull -> (PaletteItem, Int)? in
                guard seen.insert(pull.key).inserted else { return nil }
                let name = "\(pull.repo)#\(pull.number)"
                let score = words.isEmpty ? 0 : Fuzzy.score(words, in: "\(name) \(pull.title)")
                guard let score else { return nil }
                let item = PaletteItem(id: pull.key, title: pull.title, detail: "\(name) · \(section.title)", key: nil,
                                       target: .pull(pull.key))
                return (item, score)
            }
        }
        .enumerated().sorted { a, b in a.element.1 != b.element.1 ? a.element.1 > b.element.1 : a.offset < b.offset }
        .map(\.element.0)
    }

    func move(_ by: Int, in model: AppModel) {
        let count = items(model).count
        guard count > 0 else { return }
        selection = min(max(selection + by, 0), count - 1)
    }

    /// Runs the line chosen, closing the palette first so a sheet the command opens isn't under it.
    func run(_ model: AppModel, at index: Int? = nil) {
        let items = items(model)
        let at = index ?? selection
        guard items.indices.contains(at) else { return }
        close()
        switch items[at].target {
        case .command(let command):
            command.perform(in: CommandContext(model: model, fromPalette: true))
        case .pull(let key):
            model.go(toPull: key)
        }
    }
}

extension AppModel {
    /// Selects a pull request, showing a Place that lists it if what's shown doesn't.
    func go(toPull key: String) {
        // Local Changes list no pull requests, though `visibleSections` falls back to Everything's.
        let showsLocal = if case .local = destination { true } else { false }
        if showsLocal || !visibleSections.contains(where: { $0.pulls.contains { $0.key == key } }) {
            search = ""
            lists.tokens = []
            let kind = sections.first { $0.pulls.contains { $0.key == key } }?.kind
            destination = .place(Place.allCases.dropFirst().first { kind.map($0.holds) == true } ?? .everything)
        }
        selectedPull = key
        reviewing.showing = .description
    }
}

/// A match of what's typed in a title or keyword: the letters whole, best at the start of a word, else in order with
/// others between, which counts for less the more it skips.
enum Fuzzy {
    static func score(_ query: String, in text: String) -> Int? {
        let typed = query.lowercased().filter { !$0.isWhitespace }
        let words = Array(text.lowercased())
        guard !typed.isEmpty else { return 0 }
        func startsWord(_ at: Int) -> Bool { at == 0 || words[at - 1] == " " || words[at - 1] == "-" || words[at - 1] == "/" }
        let compact = String(words).filter { !$0.isWhitespace }
        if let range = String(words).range(of: typed) {
            let at = String(words).distance(from: String(words).startIndex, to: range.lowerBound)
            return (startsWord(at) ? 1000 : 700) - at
        }
        if compact.contains(typed) { return 600 }
        var score = 0
        var at = 0
        var previous = -1
        var first = -1
        for letter in typed {
            guard at < words.count, let found = words[at...].firstIndex(of: letter) else { return nil }
            if first < 0 { first = found }
            score += 10
            if found == previous + 1 { score += 15 }
            if startsWord(found) { score += 20 }
            previous = found
            at = found + 1
        }
        let skipped = previous - first + 1 - typed.count
        return max(score - skipped * 3, 1)
    }
}

extension View {
    /// What the main window does for its commands: the palette over it, and Settings, which only a view can open.
    func commandWindow(_ model: AppModel) -> some View {
        modifier(CommandWindow(model: model))
    }
}

private struct CommandWindow: ViewModifier {
    let model: AppModel
    @Environment(\.openSettings) private var openSettings

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .top) {
                if model.palette.shown { PaletteView(model: model, palette: model.palette) }
            }
            .onAppear { CommandActions.openSettings = { openSettings() } }
            .background(WindowFinder())
    }
}

/// Finds the window the view is in, for `CommandContext.windowReady`.
private struct WindowFinder: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView { Finder() }
    func updateNSView(_ view: NSView, context: Context) {}

    final class Finder: NSView {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let window { CommandActions.window = window }
        }
    }
}

/// The command palette (⌘K): a search field and what it finds, floating over the window. ↑ and ↓ choose, Return runs,
/// Escape or a click outside closes it.
struct PaletteView: View {
    let model: AppModel
    @Bindable var palette: PaletteModel
    @FocusState private var focused: Bool

    var body: some View {
        let items = palette.items(model)
        ZStack(alignment: .top) {
            // A click anywhere else closes it, as a pop-up's would.
            Color.clear
                .contentShape(.rect)
                .onTapGesture { palette.close() }
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Image(systemName: palette.query.hasPrefix("#") ? "arrow.triangle.pull" : "magnifyingglass")
                        .foregroundStyle(.secondary)
                    TextField("Run a command, or # for a pull request", text: $palette.query)
                        .textFieldStyle(.plain)
                        .font(.title3)
                        .focused($focused)
                        .onSubmit { palette.run(model) }
                        .onKeyPress(.downArrow) { palette.move(1, in: model); return .handled }
                        .onKeyPress(.upArrow) { palette.move(-1, in: model); return .handled }
                        .onKeyPress(.escape) { palette.close(); return .handled }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                Divider()
                if items.isEmpty {
                    Text(palette.query.hasPrefix("#") ? "No pull request matches." : "No command matches.")
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 20)
                } else {
                    ScrollViewReader { scroller in
                        ScrollView {
                            VStack(spacing: 0) {
                                ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                                    PaletteRow(item: item, chosen: index == palette.selection)
                                        .id(index)
                                        .onTapGesture { palette.run(model, at: index) }
                                }
                            }
                            .padding(6)
                        }
                        // Nine lines show at once; the rest scroll.
                        .frame(height: CGFloat(min(items.count, 9)) * PaletteRow.height + 12)
                        .onChange(of: palette.selection) { _, at in scroller.scrollTo(at) }
                    }
                }
            }
            .frame(width: 580)
            .background(Color(nsColor: .windowBackgroundColor), in: .rect(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(.separator))
            .shadow(color: .black.opacity(0.25), radius: 24, y: 10)
            .padding(.top, 64)
        }
        .task {
            // Asked again until it holds: focus asked for as the overlay appears is sometimes dropped.
            for _ in 0..<10 where !focused {
                focused = true
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }
}

private struct PaletteRow: View {
    static let height: CGFloat = 30
    let item: PaletteItem
    let chosen: Bool

    var body: some View {
        HStack(spacing: 10) {
            Text(item.title)
                .lineLimit(1)
                .foregroundStyle(chosen ? Color.white : Color.primary)
            Spacer(minLength: 12)
            Text(item.detail)
                .lineLimit(1)
                .font(.callout)
                .foregroundStyle(chosen ? Color.white.opacity(0.85) : Color.secondary)
            if let key = item.key {
                Text(key)
                    .font(.callout.monospaced())
                    .foregroundStyle(chosen ? Color.white.opacity(0.85) : Color.secondary)
                    .frame(minWidth: 52, alignment: .trailing)
            }
        }
        .padding(.horizontal, 10)
        .frame(height: Self.height)
        .background(chosen ? Color.accentColor : .clear, in: .rect(cornerRadius: 6))
        .contentShape(.rect)
    }
}
