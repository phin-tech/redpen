import SwiftUI

/// The window's second part around the lists (`AppAround.swift` is the first): single keys and the leader menu, kept
/// tabs, text size and appearance, Welcome and Help's tours. Each is in a file of its own; this wires them in.
@MainActor
enum Shell {
    /// Opens a window by its scene's id, set by the main window as it opens, since only a view can.
    static var openWindow: OpenWindowAction?

    /// The text sizes the View menu steps through, as a share of the standard.
    static let textSizes: [Double] = [0.85, 1, 1.15, 1.3, 1.5, 1.75, 2]

    static func stepTextSize(_ by: Int) {
        let now = NativeState.shared.stored.textSize
        let at = textSizes.firstIndex { $0 >= now - 0.001 } ?? 1
        NativeState.shared.stored.textSize = textSizes[min(max(at + by, 0), textSizes.count - 1)]
    }

    static let viewCommands: [AppCommand] = [
        AppCommand(id: "view.bigger-text", name: "Bigger Text", place: MenuPlace(spot: .view, section: 2),
                   key: CommandKey("="), keywords: ["text size", "zoom", "larger", "font"],
                   isEnabled: { _ in NativeState.shared.stored.textSize < textSizes.last! }) { _ in stepTextSize(1) },
        AppCommand(id: "view.smaller-text", name: "Smaller Text", place: MenuPlace(spot: .view, section: 2),
                   key: CommandKey("-"), keywords: ["text size", "zoom", "font"],
                   isEnabled: { _ in NativeState.shared.stored.textSize > textSizes.first! }) { _ in
            stepTextSize(-1)
        },
        AppCommand(id: "view.actual-text", name: "Actual Size", place: MenuPlace(spot: .view, section: 2),
                   key: CommandKey("0"), keywords: ["text size", "reset", "font"],
                   isEnabled: { _ in NativeState.shared.stored.textSize != 1 }) { _ in
            NativeState.shared.stored.textSize = 1
        },
        AppCommand(id: "app.leader", name: "Leader Keys", place: MenuPlace(spot: .view, section: 2),
                   keywords: ["space", "which key", "single keys", "vim"], windowBound: true,
                   isEnabled: { _ in NativeState.shared.stored.singleKeys }) { _ in SingleKeys.state.openLeader() },
    ]

    static let goCommands: [AppCommand] = [
        AppCommand(id: "go.first", name: "First Pull Request", place: MenuPlace(spot: .go, section: 1),
                   keywords: ["top", "row"]) { context in
            context.model.selectedPull = context.model.visibleSections.first?.pulls.first?.key
        },
        AppCommand(id: "go.last", name: "Last Pull Request", place: MenuPlace(spot: .go, section: 1),
                   keywords: ["bottom", "end", "row"]) { context in
            context.model.selectedPull = context.model.visibleSections.last?.pulls.last?.key
        },
    ]

    static let helpCommands: [AppCommand] = [
        AppCommand(id: "help.welcome", name: "Welcome to Red Pen", place: MenuPlace(spot: .help),
                   keywords: ["start", "sign in", "first"]) { _ in openWindow?(id: "welcome") },
        AppCommand(id: "help.tour", name: "Take a Tour", place: MenuPlace(spot: .help),
                   keywords: ["guide", "examples", "made up"], isEnabled: { _ in !Guides.shared.running }) { _ in
            Guides.shared.take(.overview)
        },
    ] + [Guide.review, .triage, .local, .agent].map { guide in
        AppCommand(id: "help.guide-\(guide.rawValue)", name: guide.title,
                   place: MenuPlace(spot: .help, submenu: "How To"), keywords: ["guide", "tour", "help"],
                   isEnabled: { _ in !Guides.shared.running }) { _ in Guides.shared.take(guide) }
    }

}

extension View {
    /// The main window's part of the shell: the key monitor, the leader menu's panel, the tabs, a tour's cards, the
    /// banner over the made-up pull requests, and Welcome at a first launch.
    func shell(_ model: AppModel) -> some View {
        modifier(ShellModifier(model: model))
    }
}

private struct ShellModifier: ViewModifier {
    let model: AppModel
    @Environment(\.openWindow) private var openWindow

    func body(content: Content) -> some View {
        content
            // Room of its own at the foot, so it covers no row or footer.
            .safeAreaInset(edge: .bottom, spacing: 0) { ExamplesBanner() }
            .overlay(alignment: .bottom) { LeaderPanel(model: model) }
            .overlay { GuideOverlay() }
            .animation(.snappy(duration: 0.2), value: SingleKeys.state.leader != nil)
            // A filter that hides the selected row takes the pull request beside it away too: the first it leaves.
            .onChange(of: model.visibleSections.flatMap { $0.pulls.map(\.key) }) { _, keys in
                guard !model.filterText.isEmpty, let selected = model.selectedPull, !keys.contains(selected) else {
                    return
                }
                model.selectedPull = keys.first
            }
            .onChange(of: model.selectedPull) { _, new in
                NativeState.shared.stored.activeTab = Tabs.isKept(new) ? new : nil
                // The menus' dimming follows now, not at the next key: a key brings them up to date only as it's
                // pressed, which is too late for the item it matches.
                CommandMenus.refresh()
            }
            .onChange(of: Tabs.kept) { CommandMenus.refresh() }
            // What a kept tab shows goes with it, to be shown again when it's gone back to.
            .onChange(of: model.reviewing.showing) { _, showing in
                if let at = Tabs.kept.firstIndex(where: { $0.key == model.selectedPull }) {
                    Tabs.kept[at].showing = showing.rawValue
                }
            }
            .task {
                Shell.openWindow = openWindow
                SingleKeys.install(model)
                Guides.shared.wire(model)
                NativeState.shared.applyAppearance()
                while !model.loaded && model.error == nil { try? await Task.sleep(for: .milliseconds(50)) }
                Tabs.restore(model)
                if let guide = Examples.guide { Guides.shared.start(guide) }
                await welcomeIfNew()
            }
    }

    /// Welcome, once, at a first launch with no Accounts, so someone who has Red Pen set up isn't shown it on
    /// updating. A drive or the made-up pull requests never open it by themselves.
    private func welcomeIfNew() async {
        guard !NativeState.shared.stored.welcomed, !Driver.isDriving, !Examples.running else { return }
        await model.preferences.load()
        if model.preferences.accounts.isEmpty {
            openWindow(id: "welcome")
        } else {
            NativeState.shared.stored.welcomed = true
        }
    }
}

/// Settings › General's part for the shell: appearance, text size and single keys.
struct ShellSettingsSection: View {
    private var state: NativeState { NativeState.shared }

    var body: some View {
        Section {
            Picker("Appearance", selection: Binding(
                get: { state.stored.appearance },
                set: { state.stored.appearance = $0; state.applyAppearance() }
            )) {
                ForEach(NativeState.Appearance.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            Picker("Text size", selection: Binding(
                get: { state.stored.textSize }, set: { state.stored.textSize = $0 }
            )) {
                ForEach(Shell.textSizes, id: \.self) { size in
                    Text(size == 1 ? "Standard" : "\(Int((size * 100).rounded()))%").tag(size)
                }
            }
            Toggle("Single keys and the Space menu", isOn: Binding(
                get: { state.stored.singleKeys }, set: { state.stored.singleKeys = $0 }
            ))
        } footer: {
            Text("Text size is the diff’s, the descriptions’ and the Agent’s; ⌘= and ⌘- change it too. Single keys "
                 + "(j and k, s l to snooze, Space for every command) act in the lists and the diff, never while "
                 + "you type.")
                .foregroundStyle(.secondary)
        }
    }
}
