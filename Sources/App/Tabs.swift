import SwiftUI

/// Pull requests kept in tabs over the pull request's column, as the GPUI app's strip of Tabs: one opened on purpose
/// (Keep in a Tab, ⌘T) stays there, with what it was showing, until it's closed, and the tabs are there again at the
/// next launch (`NativeState`). Selecting a row that isn't kept shows it as before, in no tab.
///
/// They're tabs in the window rather than the Mac's window tabs: each of those is a window of its own, and this
/// window's lists, selection, changes and Agent panel are one model that every command acts on, so a pull request per
/// window would need the whole window again for each.
@MainActor
enum Tabs {
    static var kept: [NativeState.KeptTab] {
        get { NativeState.shared.stored.tabs }
        set { NativeState.shared.stored.tabs = newValue }
    }

    static func isKept(_ key: String?) -> Bool { key.map { key in kept.contains { $0.key == key } } ?? false }

    /// Keeps the selected pull request in a tab.
    static func keep(_ pull: PullRow, _ model: AppModel) {
        guard !isKept(pull.key) else { return }
        kept.append(NativeState.KeptTab(key: pull.key, title: pull.title, showing: model.reviewing.showing.rawValue))
        NativeState.shared.stored.activeTab = pull.key
    }

    /// Closes the tab of `key`, going to the tab beside it if it was the one shown.
    static func close(_ key: String, _ model: AppModel) {
        guard let at = kept.firstIndex(where: { $0.key == key }) else { return }
        kept.remove(at: at)
        guard model.selectedPull == key else { return }
        if let beside = kept[safe: at] ?? kept[safe: at - 1] {
            go(to: beside, model)
        } else {
            NativeState.shared.stored.activeTab = nil
        }
    }

    /// Shows a kept tab: its pull request, as it was showing, in a Place that lists it.
    static func go(to tab: NativeState.KeptTab, _ model: AppModel) {
        // A tab gone back to is shown in the lists too, so a filter hiding it is cleared rather than left to take
        // the selection to its first row.
        if !model.visibleSections.contains(where: { $0.pulls.contains { $0.key == tab.key } }) {
            model.lists.tokens = []
            model.search = ""
            model.destination = .place(.everything)
        }
        model.selectedPull = tab.key
        if let showing = PullShowing(rawValue: tab.showing) { model.reviewing.showing = showing }
        NativeState.shared.stored.activeTab = tab.key
    }

    /// The tab `offset` along from the one shown, round the ends.
    static func step(_ offset: Int, _ model: AppModel) {
        guard !kept.isEmpty else { return }
        let at = kept.firstIndex { $0.key == model.selectedPull }
        let next = at.map { ($0 + offset + kept.count) % kept.count } ?? (offset > 0 ? 0 : kept.count - 1)
        go(to: kept[next], model)
    }

    /// At launch: the tab shown last, once the lists are read.
    static func restore(_ model: AppModel) {
        guard let key = NativeState.shared.stored.activeTab, let tab = kept.first(where: { $0.key == key }) else {
            return
        }
        go(to: tab, model)
    }

    static let pullCommands: [AppCommand] = [
        AppCommand(id: "tab.keep", name: "Keep in a Tab", place: MenuPlace(spot: .pullRequest, section: 6),
                   key: CommandKey("t"), keywords: ["tab", "open", "pin"], inRowMenu: true,
                   symbol: "plus.square.on.square",
                   isEnabled: { context in context.pull.map { !isKept($0.key) } ?? false }) { context in
            guard let pull = context.pull else { return }
            keep(pull, context.model)
            if context.model.selectedPull != pull.key { go(to: kept[kept.count - 1], context.model) }
        },
        AppCommand(id: "tab.close", name: "Close Tab", place: MenuPlace(spot: .pullRequest, section: 6),
                   key: CommandKey("w", [.command, .shift]), keywords: ["tab"],
                   isEnabled: { isKept($0.model.selectedPull) }) { context in
            if let key = context.model.selectedPull { close(key, context.model) }
        },
    ]

    static let goCommands: [AppCommand] = [
        AppCommand(id: "tab.next", name: "Show Next Tab", place: MenuPlace(spot: .go, section: 3),
                   key: CommandKey("]", [.command, .shift]), keywords: ["tab"],
                   isEnabled: { _ in !kept.isEmpty }) { step(1, $0.model) },
        AppCommand(id: "tab.previous", name: "Show Previous Tab", place: MenuPlace(spot: .go, section: 3),
                   key: CommandKey("[", [.command, .shift]), keywords: ["tab"],
                   isEnabled: { _ in !kept.isEmpty }) { step(-1, $0.model) },
    ]
}

/// The kept tabs, over the pull request's column while there are any.
struct TabStrip: View {
    let model: AppModel

    var body: some View {
        let tabs = Tabs.kept
        if !tabs.isEmpty {
            HStack(spacing: 2) {
                ForEach(Array(tabs.enumerated()), id: \.element.key) { index, tab in
                    let shown = tab.key == model.selectedPull
                    let previousShown = index > 0 && tabs[index - 1].key == model.selectedPull
                    if index > 0 && !shown && !previousShown {
                        Divider().frame(height: 14)
                    }
                    TabButton(tab: tab, shown: shown, model: model)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.bar)
            .overlay(alignment: .bottom) { Divider() }
        }
    }
}

private struct TabButton: View {
    let tab: NativeState.KeptTab
    let shown: Bool
    let model: AppModel
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 4) {
            Button { Tabs.close(tab.key, model) } label: {
                Image(systemName: "xmark").font(.system(size: 9, weight: .bold))
                    .frame(width: 14, height: 14)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .opacity(hovering || shown ? 1 : 0)
            .help("Close Tab")
            Text(tab.title).lineLimit(1).truncationMode(.tail)
                .fontWeight(shown ? .medium : .regular)
                .foregroundStyle(shown ? .primary : .secondary)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 4)
        .frame(minWidth: 90, maxWidth: 220)
        .background(
            shown ? AnyShapeStyle(.background) : (hovering ? AnyShapeStyle(Color.primary.opacity(0.06)) : AnyShapeStyle(.clear)),
            in: RoundedRectangle(cornerRadius: 6)
        )
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(shown ? AnyShapeStyle(.separator) : AnyShapeStyle(.clear)))
        .contentShape(Rectangle())
        .onTapGesture { Tabs.go(to: tab, model) }
        .onHover { hovering = $0 }
        .help(tab.title)
        .contextMenu {
            Button("Close Tab") { Tabs.close(tab.key, model) }
        }
    }
}
