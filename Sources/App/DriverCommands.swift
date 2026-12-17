import AppKit

enum DriverCommandSteps {
    static let words: Set<String> = [
        "menu-tree", "commands", "run-command", "expect-command", "palette", "palette-type", "palette-move",
        "palette-run", "palette-close", "palette-list", "expect-palette", "expect-palette-first",
        "expect-palette-shown",
    ]
}

/// The command system's steps, in `Commands/`.
///
/// - `menu-tree`: every menu bar item, in order, with its key, submenus indented, after the menus are brought up to
///   date as opening them would.
/// - `commands`: holds the menu bar and `AppCommands.all` to each other, failing on a menu item that isn't a command
///   (past the system's own, listed in `systemItems`), a command shown now that isn't in its menu, a key that differs
///   between a command and its item, and an id or key used twice.
/// - `run-command <id>`: runs a command as its menu item would; `expect-command <on|off> <id>`: whether it can run.
/// - `palette [query]`: opens the palette, typed into; `palette-type <query>`, `palette-move <n>` (down, or up when
///   negative), `palette-run`, `palette-close`, `palette-list` (what it offers, on stderr), and the checks
///   `expect-palette <n>` (lines offered), `expect-palette-first <title>`, `expect-palette-shown <yes|no>`.
extension Driver.Probe {
    func commandStep(_ word: String, _ rest: String) async -> Bool {
        let palette = model.palette
        switch word {
        case "menu-tree":
            CommandMenus.refresh()
            for item in NSApp.mainMenu?.items ?? [] {
                say(item.title)
                if let menu = item.submenu { tree(menu, depth: 1) }
            }
        case "commands":
            checkCommands()
        case "run-command":
            guard let command = AppCommands.command(rest) else { return fail("no command \(rest)") }
            command.perform(in: CommandContext(model: model))
            try? await Task.sleep(for: .seconds(0.5))
        case "expect-command":
            let words = rest.split(separator: " ").map(String.init)
            guard words.count == 2, let command = AppCommands.command(words[1]) else {
                return fail("expect-command <on|off> <id>")
            }
            let state = command.available(in: CommandContext(model: model)) ? "on" : "off"
            check(state == words[0], "\(words[1]) is \(state), expected \(words[0])")
        case "palette":
            palette.open(rest)
            try? await Task.sleep(for: .seconds(0.5))
        case "palette-type":
            palette.query = rest
            try? await Task.sleep(for: .seconds(0.3))
        case "palette-move":
            palette.move(Int(rest) ?? 1, in: model)
            try? await Task.sleep(for: .seconds(0.3))
        case "palette-run":
            palette.run(model)
            try? await Task.sleep(for: .seconds(0.5))
        case "palette-close":
            palette.close()
            try? await Task.sleep(for: .seconds(0.3))
        case "palette-list":
            for (index, item) in palette.items(model).prefix(20).enumerated() {
                say("  \(index == palette.selection ? ">" : " ") \(item.title)  ·  \(item.detail)  \(item.key ?? "")")
            }
        case "expect-palette":
            let count = palette.items(model).count
            check(count == Int(rest), "palette offers \(count), expected \(rest)")
        case "expect-palette-first":
            let first = palette.items(model).first?.title ?? "nothing"
            check(first == rest, "palette's first is \(first), expected \(rest)")
        case "expect-palette-shown":
            let shown = palette.shown ? "yes" : "no"
            check(shown == rest, "palette shown \(shown), expected \(rest)")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    private func tree(_ menu: NSMenu, depth: Int) {
        let indent = String(repeating: "  ", count: depth)
        for item in menu.items {
            if item.isSeparatorItem {
                say("\(indent)---")
                continue
            }
            if item.isHidden { continue }
            let key = item.keyEquivalent.isEmpty ? "" : "  [\(CommandKey.describe(item))]"
            say("\(indent)\(item.isEnabled ? "" : "(off) ")\(item.state == .on ? "✓ " : "")\(item.title)\(key)")
            if let submenu = item.submenu { tree(submenu, depth: depth + 1) }
        }
    }

    /// The system's own items, which aren't commands: by menu, then title. A submenu named here is the system's whole.
    private var systemItems: [String: Set<String>] {
        let app = ProcessInfo.processInfo.processName
        let windows = Set(NSApp.windows.map(\.title).filter { !$0.isEmpty })
        return [
            app: ["About \(app)", "Settings…", "Services", "Hide \(app)", "Hide Others", "Show All", "Quit \(app)"],
            "File": ["Close", "Close All"],
            "Edit": ["Undo", "Redo", "Cut", "Copy", "Paste", "Paste and Match Style", "Delete", "Select All",
                     "Writing Tools", "AutoFill", "Start Dictation…", "Emoji & Symbols", "Find", "Spelling and Grammar",
                     "Substitutions", "Transformations", "Speech"],
            "View": ["Show Sidebar", "Hide Sidebar", "Enter Full Screen", "Exit Full Screen", "Show Toolbar",
                     "Hide Toolbar", "Customize Toolbar…", "Show Tab Bar", "Hide Tab Bar", "Show All Tabs"],
            "Window": windows.union(["Minimize", "Minimize All", "Zoom", "Zoom All", "Fill", "Center",
                                     "Move & Resize", "Full Screen Tile", "Remove Window from Set",
                                     "Bring All to Front", "Arrange in Front", "Show Previous Tab", "Show Next Tab",
                                     "Move Tab to New Window", "Merge All Windows"]),
            "Help": ["\(app) Help"],
        ]
    }

    /// The `commands` step.
    private func checkCommands() {
        CommandMenus.refresh()
        let context = CommandContext(model: model)
        let all = AppCommands.all

        // An id or a key used twice.
        var ids = Set<String>()
        var keys: [String: String] = [:]
        for command in all {
            if !ids.insert(command.id).inserted { check(false, "the id \(command.id) is used twice") }
            guard let key = command.key?.symbol else { continue }
            if let other = keys[key] { check(false, "\(key) is both \(other) and \(command.id)") }
            keys[key] = command.id
        }

        // The menu bar's items, by where they are and their title.
        struct Found { let item: NSMenuItem; var claimed = false }
        var items: [String: Found] = [:]
        var strays: [String] = []
        let system = systemItems
        let headings = Set(AppCommands.headings.values.flatMap(\.values))
        func walk(_ menu: NSMenu, _ path: [String]) {
            for item in menu.items where !item.isSeparatorItem && !item.isHidden && item.view == nil {
                let top = path.first ?? ""
                if path.count == 1, system[top]?.contains(item.title) == true { continue }
                if let submenu = item.submenu {
                    walk(submenu, path + [item.title])
                    continue
                }
                if headings.contains(item.title) { continue }
                let place = (path + [item.title]).joined(separator: " › ")
                items[place] = Found(item: item)
                strays.append(place)
            }
        }
        for top in NSApp.mainMenu?.items ?? [] {
            if let menu = top.submenu { walk(menu, [top.title]) }
        }

        // Each command shown now, in its menu with its key.
        var shown = 0
        for command in all where command.isShown(context) {
            shown += 1
            let place = ([command.place.spot.barTitle] + [command.place.submenu].compactMap(\.self)
                + [command.title(in: context)]).joined(separator: " › ")
            guard let found = items[place] else {
                check(false, "\(command.id) isn't in the menu bar at \(place)")
                continue
            }
            items[place]?.claimed = true
            let itemKey = found.item.keyEquivalent.isEmpty ? nil : CommandKey.describe(found.item)
            if itemKey != command.key?.symbol {
                check(false, "\(command.id)'s key is \(command.key?.symbol ?? "none"), its item's \(itemKey ?? "none")")
            }
        }
        let unclaimed = strays.filter { items[$0]?.claimed == false }
        for place in unclaimed { check(false, "\(place) is in the menu bar but isn't a command") }
        check(unclaimed.isEmpty && shown > 0,
              "\(all.count) commands, \(shown) shown now, each in its menu; \(strays.count) menu items, each a command")
    }
}
