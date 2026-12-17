import AppKit
import SwiftUI

extension Driver.Probe {
    /// The shell's second part: single keys and the leader menu (`SingleKeys.swift`), kept tabs (`Tabs.swift`), text
    /// size (`Shell.swift`), Welcome and Help's tours (`Welcome.swift`, `Guides.swift`), and the String Catalog.
    ///
    /// - `ui-keys-check`: every key runs a command, and none is both a key and the start of a sequence.
    /// - `ui-focus <list|diff|search|window>`: gives that the keys. `expect-ui-place <lists|diff|none>`: where a
    ///   single key would act now.
    /// - `expect-ui-row <n|last|none>`: the row selected, from 1. `expect-ui-search <text>`: what's typed to filter.
    ///   `expect-ui-offscreen`: no window of the app on any screen. `expect-ui-window <shown|none>`: the main window. `ui-menu-key <letter>`: every menu item with that key.
    /// - `expect-ui-leader <none|open|keys>`, `expect-ui-pending <none|keys>`: the leader menu, and a sequence begun.
    /// - `ui-tabs-clear`, `ui-restore` (reads the state file again and shows the tab shown last, as a launch does),
    ///   `expect-ui-tabs <n> [shown key|none]`, `expect-ui-tab-showing <key> <description|changes|checks>`.
    /// - `ui-text <size>`, `expect-ui-text <size>`, `expect-ui-diff-line <points>`.
    /// - `ui-welcome`, `ui-welcome-step <n>`, `ui-welcome-shot <png>`, `ui-welcome-close`,
    ///   `expect-ui-welcome <shown|none>`.
    /// - `ui-guide <overview|review|triage|local|agent>`, `ui-guide-next`, `ui-guide-back`, `ui-guide-end`,
    ///   `expect-ui-guide <none|guide step>`, `expect-ui-target <name>` (a tour can point at it),
    ///   `expect-ui-said <words>`, `expect-ui-examples <yes|no>`, `expect-ui-rows-made-up`.
    /// - `ui-strings`: writes the String Catalog's keys from the commands; `expect-ui-strings`: every command's name
    ///   is one.
    func uiStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        let words = rest.split(separator: " ").map(String.init)
        switch word {
        case "ui-keys-check":
            let problems = SingleKeys.problems()
            problems.forEach { say("  \($0)") }
            check(problems.isEmpty, "\(SingleKeys.bindings.count) keys and the leader's \(Leader.tree.commands.count) "
                + "commands, \(problems.count) problems")
        case "ui-focus":
            // The toolbar's search field is made once the window has been laid out.
            var found = focusTarget(rest, in: window)
            for _ in 0..<40 where found == nil {
                try? await Task.sleep(for: .milliseconds(50))
                found = focusTarget(rest, in: window)
            }
            guard let target = found else { return fail("nothing to focus as \(rest)") }
            window.makeFirstResponder(target)
            try? await Task.sleep(for: .seconds(0.2))
            say("first responder \(window.firstResponder.map { String(describing: type(of: $0)) } ?? "none")")
        case "expect-ui-place":
            let place = SingleKeys.place(in: window).map { "\($0)" } ?? "none"
            check(place == rest, "keys act in \(place), expected \(rest) (focus on "
                + "\(window.firstResponder.map { "\(type(of: $0))" } ?? "nothing"))")
        case "expect-ui-row":
            let keys = model.visibleSections.flatMap(\.pulls).map(\.key)
            let row = model.selectedPull.flatMap { keys.firstIndex(of: $0) }.map { "\($0 + 1)" } ?? "none"
            let wanted = rest == "last" ? "\(keys.count)" : rest
            check(row == wanted, "row \(row) of \(keys.count) selected, expected \(rest)")
        case "ui-menu-key":
            func walk(_ menu: NSMenu, _ path: String) {
                for item in menu.items {
                    if let sub = item.submenu { walk(sub, path + " › " + item.title) }
                    if item.keyEquivalent.lowercased() == rest {
                        say("  \(path) › \(item.title) [\(CommandKey.describe(item))] raw “\(item.keyEquivalent)” "
                            + "mask \(item.keyEquivalentModifierMask.rawValue) action \(item.action.map { "\($0)" } ?? "none") "
                            + "hidden \(item.isHidden) "
                            + "enabled \(item.isEnabled) alternate \(item.isAlternate)")
                    }
                }
            }
            if let menu = NSApp.mainMenu { walk(menu, "") }
        case "expect-ui-offscreen":
            let on = NSApp.windows.filter { window in
                // macOS keeps a corner of a titled window on a screen however far it's moved, so a see-through
                // one counts as off.
                window.isVisible && window.alphaValue > 0 && window.level < .statusBar
                    && !String(describing: type(of: window)).contains("StatusBar")
                    && NSScreen.screens.contains { $0.frame.intersects(window.frame) }
            }
            check(on.isEmpty, on.isEmpty ? "every window off screen"
                : "on screen: " + on.map { "\(type(of: $0)) “\($0.title)” at \($0.frame)" }.joined(separator: ", "))
        case "expect-ui-window":
            let shown = window.isVisible ? "shown" : "none"
            check(shown == rest, "the main window \(shown), expected \(rest)")
        case "expect-ui-search":
            check(model.search == rest, "the search field has “\(model.search)”, expected “\(rest)”")
        case "expect-ui-leader":
            let leader = SingleKeys.state.leader.map { $0.isEmpty ? "open" : String($0) } ?? "none"
            check(leader == rest, "leader \(leader), expected \(rest)")
        case "expect-ui-pending":
            let pending = SingleKeys.state.pending.isEmpty ? "none" : SingleKeys.state.pending.joined(separator: " ")
            check(pending == rest, "pending \(pending), expected \(rest)")
        case "ui-tabs-clear":
            Tabs.kept = []
        case "ui-restore":
            NativeState.shared.reread()
            model.selectedPull = nil
            model.reviewing.showing = .description
            Tabs.restore(model)
            try? await Task.sleep(for: .seconds(0.5))
        case "expect-ui-tabs":
            let shown = Tabs.isKept(model.selectedPull) ? model.selectedPull ?? "none" : "none"
            let got = "\(Tabs.kept.count)" + (words.count > 1 ? " \(shown)" : "")
            check(got == rest, "tabs \(got), expected \(rest)")
        case "expect-ui-tab-showing":
            guard words.count == 2, let tab = Tabs.kept.first(where: { $0.key == words[0] })
            else { return fail("no tab \(words.first ?? "")") }
            check(tab.showing == words[1], "tab \(tab.key) shows \(tab.showing), expected \(words[1])")
        case "ui-text":
            guard let size = Double(rest) else { return fail("ui-text wants a size") }
            NativeState.shared.stored.textSize = size
            try? await Task.sleep(for: .seconds(0.5))
        case "expect-ui-text":
            let size = NativeState.shared.stored.textSize
            check(abs(size - (Double(rest) ?? -1)) < 0.001, "text size \(size), expected \(rest)")
        case "expect-ui-diff-line":
            let table = tables(in: window).first { $0 is DiffTable }
            let height = (0..<(table?.numberOfRows ?? 0)).lazy.map { table!.rect(ofRow: $0).height }
                .first { $0 < Metrics.file && $0 > 0 }
            check(height == CGFloat(Double(rest) ?? -1), "a line is \(height.map { "\($0)" } ?? "none") high, "
                + "expected \(rest)")
        case "ui-welcome":
            // The drive's own window, never the scene's, which SwiftUI would order onto a screen first.
            if welcomeWindow == nil { DriverWindows.drivenWelcome = DriverWindows.welcome(model) }
            try? await Task.sleep(for: .seconds(0.6))
        case "ui-welcome-step":
            NotificationCenter.default.post(name: WelcomeView.goTo, object: Int(rest))
            try? await Task.sleep(for: .seconds(0.5))
        case "ui-welcome-shot":
            guard let shown = welcomeWindow else { return fail("no Welcome window") }
            shown.contentView?.layoutSubtreeIfNeeded()
            shown.display()
            try? await Task.sleep(for: .seconds(0.5))
            saveShot(shown, to: rest)
        case "ui-welcome-close":
            welcomeWindow?.orderOut(nil)
            DriverWindows.drivenWelcome = nil
            try? await Task.sleep(for: .seconds(0.3))
        case "expect-ui-welcome":
            let shown = welcomeWindow?.isVisible == true ? "shown" : "none"
            check(shown == rest, "Welcome \(shown), expected \(rest)")
        case "ui-guide":
            guard let guide = Guide(rawValue: rest) else { return fail("no guide \(rest)") }
            Guides.shared.take(guide)
            try? await Task.sleep(for: .seconds(0.8))
        case "ui-guide-next":
            Guides.shared.next()
            try? await Task.sleep(for: .seconds(0.8))
        case "ui-guide-back":
            Guides.shared.back()
            try? await Task.sleep(for: .seconds(0.5))
        case "ui-guide-end":
            Guides.shared.end()
            try? await Task.sleep(for: .seconds(0.3))
        case "expect-ui-guide":
            let guides = Guides.shared
            let got = guides.guide.map { "\($0.rawValue) \(guides.index + 1)" } ?? "none"
            check(got == rest, "guide \(got), expected \(rest)")
        case "expect-ui-target":
            let frame = Guides.shared.targets[rest]
            check((frame?.width ?? 0) > 50 && (frame?.height ?? 0) > 50,
                  "\(rest) is at \(frame.map { "\($0)" } ?? "nowhere")")
        case "expect-ui-said":
            let said = Guides.shared.said ?? "nothing"
            check(said.contains(rest), "said \(said), expected \(rest)")
        case "expect-ui-examples":
            let made = Examples.running && model.engine?.core.isMadeUp() == true ? "yes" : "no"
            check(made == rest, "made up \(made), expected \(rest)")
        case "ui-strings":
            return writeStrings(to: rest.isEmpty ? "Sources/App/Localizable.xcstrings" : rest)
        case "expect-ui-strings":
            guard let data = try? Data(contentsOf: URL(filePath: "Sources/App/Localizable.xcstrings")),
                  let catalog = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let strings = catalog["strings"] as? [String: Any]
            else { return fail("no String Catalog to read") }
            let missing = Self.catalogKeys().filter { strings[$0] == nil }
            missing.prefix(10).forEach { say("  not in the catalog: \($0)") }
            check(missing.isEmpty, "\(strings.count) keys in the catalog, \(missing.count) missing")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    private var welcomeWindow: NSWindow? {
        NSApp.windows.first { $0.identifier?.rawValue.contains("welcome") == true && $0.isVisible }
    }

    private func tables(in window: NSWindow) -> [NSTableView] {
        var found: [NSTableView] = []
        func find(_ view: NSView) {
            if let table = view as? NSTableView { found.append(table) }
            view.subviews.forEach(find)
        }
        if let content = window.contentView { find(content) }
        return found.sorted { $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX }
    }

    private func focusTarget(_ name: String, in window: NSWindow) -> NSResponder? {
        switch name {
        case "list":
            // The queue's, beside the sidebar's.
            let lists = tables(in: window).filter { !($0 is DiffTable) }
            return lists.count > 1 ? lists[1] : lists.first
        case "diff":
            return tables(in: window).first { $0 is DiffTable }
        case "search":
            var field: NSSearchField?
            func find(_ view: NSView) {
                if field == nil, let search = view as? NSSearchField { field = search }
                view.subviews.forEach(find)
            }
            if let frame = window.contentView?.superview { find(frame) }
            return field
        case "window":
            return window
        default:
            return nil
        }
    }

    private func saveShot(_ window: NSWindow, to path: String) {
        guard let view = window.contentView?.superview,
              let image = view.bitmapImageRepForCachingDisplay(in: view.bounds)
        else { return }
        view.cacheDisplay(in: view.bounds, to: image)
        do {
            try image.representation(using: .png, properties: [:])?.write(to: URL(filePath: path))
        } catch {
            check(false, "couldn't save \(path): \(error)")
        }
    }

    /// What the String Catalog must hold: every command's name and its submenus', and the menus' own titles.
    static func catalogKeys() -> [String] {
        let commands = AppCommands.all
        let names = commands.map(\.name) + commands.compactMap(\.place.submenu) + MenuSpot.allCases.map(\.title)
            + AppCommands.headings.values.flatMap(\.values)
        return Array(Set(names)).sorted()
    }

    /// Writes the String Catalog with `catalogKeys`, keeping any translations already in it. English is the key
    /// and the source language, as the GPUI app's `locales/app.toml` is.
    private func writeStrings(to path: String) -> Bool {
        let url = URL(filePath: path)
        var strings: [String: Any] = [:]
        if let data = try? Data(contentsOf: url),
           let catalog = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let kept = catalog["strings"] as? [String: Any] {
            strings = kept
        }
        for key in Self.catalogKeys() where strings[key] == nil {
            strings[key] = ["extractionState": "manual"]
        }
        let catalog: [String: Any] = ["sourceLanguage": "en", "strings": strings, "version": "1.0"]
        do {
            let data = try JSONSerialization.data(withJSONObject: catalog, options: [.prettyPrinted, .sortedKeys])
            try data.write(to: url, options: .atomic)
            say("wrote \(strings.count) keys to \(path)")
            return true
        } catch {
            return fail("couldn't write \(path): \(error)")
        }
    }
}
