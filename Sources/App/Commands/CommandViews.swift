import SwiftUI

/// The menu bar, made from `AppCommands.all`: Red Pen's own menus, and its items in the system's.
struct AppCommandMenus: Commands {
    let model: AppModel

    var body: some Commands {
        SidebarCommands()
        CommandGroup(after: .appSettings) { CommandMenuContent(spot: .app, model: model) }
        CommandGroup(replacing: .newItem) { CommandMenuContent(spot: .file, model: model) }
        CommandGroup(after: .textEditing) { CommandMenuContent(spot: .edit, model: model) }
        CommandGroup(after: .toolbar) { CommandMenuContent(spot: .viewTop, model: model) }
        CommandGroup(after: .sidebar) {
            CommandMenuContent(spot: .view, model: model)
            // Apart from what the system adds below, Enter Full Screen.
            Divider()
        }
        CommandMenu("Pull Request") { CommandMenuContent(spot: .pullRequest, model: model) }
        CommandMenu("Go") { CommandMenuContent(spot: .go, model: model) }
        CommandMenu("Ask") { CommandMenuContent(spot: .ask, model: model) }
        CommandMenu("Changes") { CommandMenuContent(spot: .changes, model: model) }
        CommandGroup(replacing: .help) { CommandMenuContent(spot: .help, model: model) }
    }
}

/// A menu's items, from the commands in it: in the menu bar with only the model to act on, or in a row's menu with
/// the row that was clicked.
struct CommandMenuContent: View {
    let spot: MenuSpot
    let context: CommandContext
    /// Whether only what a row's menu shows is wanted.
    var rowMenu = false

    init(spot: MenuSpot, model: AppModel) {
        self.spot = spot
        context = CommandContext(model: model)
    }

    init(spot: MenuSpot, context: CommandContext, rowMenu: Bool) {
        self.spot = spot
        self.context = context
        self.rowMenu = rowMenu
    }

    var body: some View {
        // Reading the clock makes SwiftUI draw the items again whenever `CommandMenus.refresh` asks.
        let _ = CommandMenus.clock.tick
        let sections = MenuLayout.sections(spot, rowMenu: rowMenu)
        let headings = AppCommands.headings[spot] ?? [:]
        ForEach(Array(sections.enumerated()), id: \.offset) { index, section in
            // A section with a heading brings its own lines, except after one without.
            if index > 0 && (headings[section.number] == nil || headings[sections[index - 1].number] == nil) {
                Divider()
            }
            if let heading = headings[section.number] {
                Section(heading) { entries(section.entries) }
            } else {
                entries(section.entries)
            }
        }
    }

    @ViewBuilder private func entries(_ entries: [MenuLayout.Entry]) -> some View {
        ForEach(entries) { entry in
            switch entry {
            case .command(let command):
                CommandItem(command: command, context: context, symbol: rowMenu)
            case .submenu(let name, let subsections):
                let all = subsections.flatMap(\.self)
                Group {
                    if rowMenu, let symbol = AppCommands.submenuSymbols[name] {
                        Menu(name, systemImage: symbol) { submenu(subsections) }
                    } else {
                        Menu(name) { submenu(subsections) }
                    }
                }
                .disabled(!all.contains { $0.available(in: context) })
            }
        }
    }

    @ViewBuilder private func submenu(_ subsections: [[AppCommand]]) -> some View {
        ForEach(Array(subsections.enumerated()), id: \.offset) { index, commands in
            if index > 0 { Divider() }
            ForEach(commands) { CommandItem(command: $0, context: context, symbol: rowMenu) }
        }
    }
}

/// One command as a menu item, or a button: its title, key and tick as they are now, dimmed when it can't run.
struct CommandItem: View {
    let command: AppCommand
    let context: CommandContext
    /// Whether to show its picture, as a row's menu does.
    var symbol = false

    var body: some View {
        if command.isShown(context) {
            // The English is the key in the String Catalog (`Localizable.xcstrings`), and shows with no translation.
            let title = Bundle.main.localizedString(forKey: command.title(in: context), value: nil, table: nil)
            Group {
                if let isOn = command.isOn {
                    Toggle(title, isOn: Binding(get: { isOn(context) }, set: { _ in command.perform(in: context) }))
                } else if symbol, let image = command.symbol {
                    Button(title, systemImage: image) { command.perform(in: context) }
                } else {
                    Button(title) { command.perform(in: context) }
                }
            }
            .keyboardShortcut(command.key.map { KeyboardShortcut($0.equivalent, modifiers: $0.modifiers) })
            .disabled(!command.isEnabled(context))
        }
    }
}

/// A button elsewhere in the window that does what a command does: the toolbar's, and the sidebar's.
struct CommandButton: View {
    let id: String
    let model: AppModel
    var title: String?
    var symbol: String?

    var body: some View {
        if let command = AppCommands.command(id) {
            let context = CommandContext(model: model)
            Button(title ?? command.title(in: context), systemImage: symbol ?? command.symbol ?? "circle") {
                command.perform(in: context)
            }
            .disabled(!command.available(in: context))
        }
    }
}

/// How a menu's commands are laid out: its sections in order, each a run of items and submenus, a submenu where its
/// first command is.
enum MenuLayout {
    enum Entry: Identifiable {
        case command(AppCommand)
        case submenu(String, [[AppCommand]])

        var id: String {
            switch self {
            case .command(let command): command.id
            case .submenu(let name, _): "submenu \(name)"
            }
        }
    }

    struct Section {
        let number: Int
        var entries: [Entry]
    }

    @MainActor
    static func sections(_ spot: MenuSpot, rowMenu: Bool = false) -> [Section] {
        let commands = AppCommands.all.filter { $0.place.spot == spot && (!rowMenu || $0.inRowMenu) }
        var sections: [Section] = []
        for command in commands {
            let number = command.place.section
            if sections.last?.number != number { sections.append(Section(number: number, entries: [])) }
            guard let name = command.place.submenu else {
                sections[sections.count - 1].entries.append(.command(command))
                continue
            }
            if sections[sections.count - 1].entries.contains(where: { $0.id == "submenu \(name)" }) { continue }
            let inside = commands.filter { $0.place.submenu == name && $0.place.section == number }
            let subsections = Dictionary(grouping: inside, by: \.place.subsection).sorted { $0.key < $1.key }
                .map(\.value)
            sections[sections.count - 1].entries.append(.submenu(name, subsections))
        }
        return sections
    }
}
