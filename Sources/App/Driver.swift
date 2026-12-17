import AppKit
import SwiftUI

/// Drives the app without it coming forward, for captures and checks: with `REDPEN_STEPS` set, the window is put off
/// every screen and ignores the mouse, the steps run in order, and the app quits with a failure if any check failed.
///
/// Steps are separated by `;`, each a word and what it's given:
///
/// - `wait [seconds]`: half a second unless said.
/// - `place <everything|review|team|yours|following|picked>`, `select <key|first>`, `local <folder>`: what's shown.
/// - `note <words>`: a note on the first added line of the open changes. `line <path>:<n>`: goes to a line of them.
/// - `hold <later|tomorrow|monday|dismiss>`: the selected pull request.
/// - `undo`, `redo`: the window's.
/// - `key <keys>`: typed into the window's focused view, a character at a time, or one named key (`return`,
///   `escape`, `tab`, `delete`, `space`, `up`, `down`, `left`, `right`), after any of `ctrl-`, `opt-`, `shift-`, `cmd-`.
/// - `expect-rows <n>`, `expect-selected <key|none>`, `expect-notes <n>`: checks, said as `ok` or `FAILED` on stderr.
/// - `focus <n>`: the focus to the `n`th table from the left (0 the sidebar). `shortcuts`: every menu key, failing on
///   one used twice.
/// - `state`: what's shown, on stderr. `rows`: each table's row heights, on stderr.
/// - `shot <png>`: the window as it is. `quit`: ends, as the last step does.
/// - `settings <general|accounts|agent|apps|reviewing>`: opens Settings, off every screen, on that pane.
///   `settings-shot <png>`: the Settings window as it is.
/// - `set-refresh <minutes>`, `remove-account first`: changes made as Settings makes them, on the copy.
/// - `expect-refresh <minutes>`, `expect-accounts <n>`, `expect-menubar <n>` (the Review Queue's count there),
///   `expect-refreshing <yes|no>`, `refresh` (⌘R's, which only rereads the lists in a scripted run).
/// - `fetching <step words|problem|clear>`: shows a refresh's progress or an Account's error, as one would, with no
///   Forge asked. `adding-account`: opens the Add Account sheet. `sheet-shot <png>`: the Settings window's sheet.
/// - The Agent panel's, in `DriverAgent.swift`: `agent-show`, `agent-all <on|off>`, `agent-stand-in`, `agent-send`,
///   events as the agent would say them (`agent-say`, `agent-think`, `agent-tool`, `agent-tool-end`, `agent-done`,
///   `agent-fail`, `agent-end`), `agent-wait`, `agent-state`, and `expect-agent…` checks.
/// - The agent's other work (Settings › Agent and Apps, specialists, validators, the tour's threads), in
///   `DriverAgentWork.swift`: each starts `ai-` or `expect-ai-`.
/// - The lists' (filter, Saved Searches, Snooze until, Exclude), in `DriverLists.swift`: each starts `lists-`.
/// - The lists' second part (marks, stacks, following, organizations, refreshing one), in `DriverLists2.swift`: each
///   starts `lists2-`.
/// - Replies, edits, suggestions, Answers, House note files and how notes are set, in `DriverNotes.swift`: each starts
///   `notes-` or `expect-notes-`.
/// - How the diff looks, in `DriverLook.swift`: side by side, whole files, what's new, the kinds shown; each starts
///   `look-` or `expect-look`.
/// - The diff's, in `DriverDiff.swift`: `diff-select`, `diff-drag`, `diff-click`, `diff-copy`, `diff-select-all`,
///   `diff-move`, `hide-whitespace`, `diff-state`, and `expect-copied`, `expect-diff-…` checks.
/// - Reviewing: `pull-patch <file>` (the selected pull request's patch, in place of its Forge), `show
///   <description|changes>`, `note-in <ink> <words>`, `select-note <n>`, `act <resolve|promote|delete|ink>` on it,
///   `viewed <path|first>`, `review`, `cancel-review`, `post-review <summary>` (refused: a drive never posts),
///   `sheet-shot <png>`, `dismiss-alert`; checks `expect-files <n>`, `expect-viewed <n>`, `expect-note <n>
///   <ink|resolved|open|promoted|unpromoted…>`, `expect-draft <on lines> <in summary>`, `expect-sheet <shown|none>`,
///   `expect-said <words>` (the sheet's or the alert's).
/// - The commands' and the palette's, in `DriverCommands.swift`: `menu-tree`, `commands`, `run-command`,
///   `expect-command`, `palette…` and `expect-palette…`. `key` brings the menus up to date before a key equivalent, as
///   the app does.
/// - Review a Pull Request…, in `DriverPicks.swift`: `pick-…` and `expect-pick…`.
/// - The app around the window (links, the shortcut, Open With, Hooks, the command line, crash reports), in
///   `DriverShell.swift`: each starts `shell-`.
/// - Rounds on Local Changes, in `DriverRounds.swift`: each starts `round-` or `expect-round`.
/// - Conflicts in Local Changes' clone, in `DriverConflicts.swift`: each starts `conflicts-` or `expect-conflicts`.
/// - Single keys, the leader menu, kept tabs, text size, Welcome and Help's tours, in `DriverUI.swift`: each starts
///   `ui-` or `expect-ui-`.
/// - Triggers, in `DriverTriggers.swift`: each starts `trigger-`.
/// - On the Forge and Checks, in `DriverActions.swift`: `forge-…`, `checks-…` and their `expect-…` checks. The Changes menu follows the key window, which a hidden run hasn't, so these act on the
///   model as its items do.
///
/// A slice of the app that needs a step adds a `case` to `run(_:_:)`; the rest of the file stays as it is.
struct Driver: NSViewRepresentable {
    static var steps: String? { ProcessInfo.processInfo.environment["REDPEN_STEPS"] }
    static var isDriving: Bool { steps != nil }
    let model: AppModel

    func makeNSView(context: Context) -> NSView {
        let probe = Probe(model: model)
        probe.openSettings = context.environment.openSettings
        return probe
    }
    func updateNSView(_ view: NSView, context: Context) {}

    final class Probe: NSView {
        let model: AppModel
        private var started = false
        private var failures = 0
        var openSettings: OpenSettingsAction?

        init(model: AppModel) {
            self.model = model
            super.init(frame: .zero)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError("not made from a nib") }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window, let steps = Driver.steps, !started else { return }
            started = true
            // Off every screen rather than see-through, so lists lay out as they do in a window you can see.
            if Driver.inForeground {
                comeForward(window)
            } else {
                // Every window off screen before it's drawn (DriverWindows), and this one kept there as SwiftUI resizes it.
                Driver.keepOffScreen(window)
                DriverWindows.install()
                // Key within this app, so focused values reach the menus; the app itself stays in the background.
                window.makeKey()
            }
            let parsed = steps.split(separator: ";").map {
                $0.trimmingCharacters(in: .whitespaces).split(separator: " ", maxSplits: 1).map(String.init)
            }.filter { !$0.isEmpty }
            Task {
                // The lists are read as the window opens.
                while !model.loaded && model.error == nil { try? await Task.sleep(for: .milliseconds(50)) }
                for step in parsed {
                    say("> \(step.joined(separator: " "))")
                    if await !run(step[0], step.count > 1 ? step[1] : "", in: window) { break }
                }
                exit(failures == 0 ? 0 : 1)
            }
        }

        /// Runs one step; false ends the run.
        private func run(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
            switch word {
            case "wait":
                try? await Task.sleep(for: .seconds(Double(rest) ?? 0.5))
            case "place":
                guard let place = Place(rawValue: rest) else { return fail("no place \(rest)") }
                model.destination = .place(place)
            case "select":
                model.selectedPull = rest == "first" ? model.visibleSections.first?.pulls.first?.key : rest
            case "local":
                model.open(folder: rest)
                while model.changes?.folder != rest && model.error == nil {
                    try? await Task.sleep(for: .milliseconds(50))
                }
            case "note":
                guard let file = model.changes?.files.first,
                      let line = file.lines.first(where: { $0.kind == .added })
                else { return fail("no added line to note on") }
                await model.addNote(path: file.path, line: line, body: rest)
            case "line":
                let parts = rest.split(separator: ":")
                guard parts.count == 2, let number = UInt32(parts[1]) else { return fail("line wants path:n") }
                model.jumpToLine = LinePlace(path: String(parts[0]), line: number, oldSide: false)
                try? await Task.sleep(for: .seconds(0.5))
            case "expect-notes":
                let notes = model.changes?.notes.count ?? 0
                check(notes == Int(rest), "\(notes) notes, expected \(rest)")
            case "pull-patch", "show", "note-in", "select-note", "act", "viewed", "review", "cancel-review",
                 "post-review", "sheet-shot", "expect-files", "expect-viewed", "expect-note", "expect-draft",
                 "expect-sheet", "expect-said", "dismiss-alert":
                return await review(word, rest, in: window)
            case "hold":
                guard let pull = model.pull else { return fail("nothing selected to hold") }
                let snooze: Snooze? = switch rest {
                case "later": .later
                case "tomorrow": .tomorrow
                case "monday": .monday
                default: nil
                }
                await model.hold(pull, snooze)
            case "undo":
                model.undoManager?.undo()
                try? await Task.sleep(for: .seconds(0.5))
            case "redo":
                model.undoManager?.redo()
                try? await Task.sleep(for: .seconds(0.5))
            case "key":
                // In the foreground, keys go where a person's would: the key window, which may be a sheet.
                type(rest, in: Driver.inForeground ? NSApp.keyWindow ?? window : window)
                try? await Task.sleep(for: .seconds(0.3))
            case "expect-rows":
                let rows = model.visibleSections.reduce(0) { $0 + $1.pulls.count }
                check(rows == Int(rest), "\(rows) rows, expected \(rest)")
            case "expect-selected":
                let selected = model.selectedPull ?? "none"
                check(selected == rest, "selected \(selected), expected \(rest)")
            case "state":
                let rows = model.visibleSections.reduce(0) { $0 + $1.pulls.count }
                say("place \(model.place.rawValue), \(rows) rows, selected \(model.selectedPull ?? "none"), "
                    + "changes \(model.changes.map { "\($0.files.count) files, \($0.notes.count) notes" } ?? "none"), "
                    + "error \(model.error ?? "none")")
            case "shortcuts":
                // Every menu item with a key, and any key two items share, which the Mac would give only one.
                var seen: [String: String] = [:]
                func walk(_ menu: NSMenu, _ path: String) {
                    for item in menu.items {
                        let name = path.isEmpty ? item.title : "\(path) › \(item.title)"
                        if let submenu = item.submenu { walk(submenu, name); continue }
                        guard !item.keyEquivalent.isEmpty else { continue }
                        let mask = item.keyEquivalentModifierMask
                        let key = (mask.contains(.control) ? "⌃" : "") + (mask.contains(.option) ? "⌥" : "")
                            + (mask.contains(.shift) ? "⇧" : "") + (mask.contains(.command) ? "⌘" : "")
                            + item.keyEquivalent.unicodeScalars.map { String(format: "%04X", $0.value) }.joined()
                        say("  \(key)  \(name)\(item.isEnabled ? "" : " (dimmed)")")
                        if let other = seen[key] { check(false, "\(key) is both \(other) and \(name)") }
                        seen[key] = name
                    }
                }
                // A menu brings its items up to date as it opens; this is that, for every menu.
                func update(_ menu: NSMenu) { menu.update(); menu.items.compactMap(\.submenu).forEach(update) }
                if let menu = NSApp.mainMenu { update(menu); walk(menu, "") }
            case "focus":
                // The `n`th table in the window (0 is the sidebar's or the queue's, as `rows` lists them).
                var tables: [NSTableView] = []
                func find(_ view: NSView) {
                    if let table = view as? NSTableView { tables.append(table) }
                    view.subviews.forEach(find)
                }
                if let content = window.contentView { find(content) }
                let sorted = tables.sorted { $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX }
                guard let index = Int(rest), sorted.indices.contains(index) else { return fail("no table \(rest)") }
                window.makeFirstResponder(sorted[index])
            case "rows":
                report(window.contentView)
            case "shot":
                // A window off every screen may not have drawn yet, and a list measures its rows as it draws them.
                window.contentView?.layoutSubtreeIfNeeded()
                window.display()
                try? await Task.sleep(for: .seconds(0.5))
                save(window, to: rest)
            case "settings":
                guard let pane = SettingsPane(rawValue: rest) else { return fail("no pane \(rest)") }
                model.preferences.pane = pane
                let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
                if settingsWindow == nil { openSettings?() }
                for _ in 0..<40 where settingsWindow == nil { try? await Task.sleep(for: .milliseconds(50)) }
                try? await Task.sleep(for: .seconds(0.5))
                guard let shown = settingsWindow else { return fail("no Settings window") }
                say("settings at \(shown.frame.origin), front app kept: "
                    + "\(NSWorkspace.shared.frontmostApplication?.processIdentifier == front)")
            case "settings-shot":
                guard let shown = settingsWindow else { return fail("no Settings window") }
                shown.contentView?.layoutSubtreeIfNeeded()
                shown.display()
                try? await Task.sleep(for: .seconds(0.5))
                save(shown, to: rest)
            case "set-refresh":
                guard let minutes = UInt32(rest) else { return fail("set-refresh wants minutes") }
                model.preferences.change { $0.refreshMinutes = minutes }
                try? await Task.sleep(for: .seconds(0.3))
            case "expect-refresh":
                await model.preferences.load()
                let minutes = model.preferences.settings.map { "\($0.refreshMinutes)" } ?? "none"
                check(minutes == rest, "refresh every \(minutes), expected \(rest)")
            case "remove-account":
                guard let account = model.preferences.accounts.first else { return fail("no account to remove") }
                await model.preferences.remove(account)
            case "expect-accounts":
                let accounts = model.preferences.accounts.count
                check(accounts == Int(rest), "\(accounts) accounts, expected \(rest)")
            case "expect-menubar":
                let count = model.reviewQueue.count
                check(count == Int(rest), "\(count) in the menu bar, expected \(rest)")
            case "refresh":
                await model.refresh()
            case "expect-refreshing":
                let refreshing = model.fetch.refreshing || model.fetch.timer != nil ? "yes" : "no"
                check(refreshing == rest, "refreshing \(refreshing), expected \(rest)")
            case "fetching":
                model.fetch.refreshing = !["problem", "clear"].contains(rest)
                model.fetch.line = model.fetch.refreshing ? rest : nil
                model.fetch.problems = rest == "problem" ? ["me@github.com: couldn’t reach github.com"] : []
                try? await Task.sleep(for: .seconds(0.3))
            case "adding-account":
                model.preferences.addingAccount = true
                try? await Task.sleep(for: .seconds(0.8))
            case let word where word.hasPrefix("forge") || word.hasPrefix("expect-forge")
                || word.hasPrefix("checks") || word.hasPrefix("expect-checks"):
                return await forgeStep(word, rest, in: window)
            case let word where word.hasPrefix("diff-") || word.hasPrefix("expect-diff") || word == "hide-whitespace"
                || word == "expect-copied":
                return await diffStep(word, rest, in: window)
            case let word where word.hasPrefix("ai-") || word.hasPrefix("expect-ai-"):
                return await agentWorkStep(word, rest, in: window)
            case let word where word.hasPrefix("look-") || word.hasPrefix("expect-look"):
                return await lookStep(word, rest, in: window)
            case let word where word.hasPrefix("notes-") || word.hasPrefix("expect-notes-"):
                return await notesStep(word, rest, in: window)
            case let word where word.hasPrefix("agent-") || word.hasPrefix("expect-agent"):
                return await agentStep(word, rest)
            case let word where word.hasPrefix("live-"):
                return await liveStep(word, rest, in: window)
            case let word where word.hasPrefix("lists2-"):
                return await lists2Step(word, rest)
            case let word where word.hasPrefix("lists-"):
                return await listsStep(word, rest)
            case let word where DriverCommandSteps.words.contains(word):
                return await commandStep(word, rest)
            case "menu-dump":
                return menuDump(rest)
            case "time-redraw":
                return await timeRedraw(rest, in: window)
            case "app-state":
                return appState()
            case "expect-menu":
                return expectMenu(rest)
            case let word where word.hasPrefix("pick-") || word.hasPrefix("expect-pick"):
                return await pickStep(word, rest, in: window)
            case let word where word.hasPrefix("shell-"):
                return await shellStep(word, rest, in: window)
            case let word where word.hasPrefix("conflicts-") || word.hasPrefix("expect-conflicts"):
                return await conflictsStep(word, rest, in: window)
            case let word where word.hasPrefix("round-") || word.hasPrefix("expect-round"):
                return await roundStep(word, rest, in: window)
            case let word where word.hasPrefix("live-"):
                return await liveStep(word, rest)
            case let word where word.hasPrefix("trigger-"):
                return await triggerStep(word, rest)
            case let word where word.hasPrefix("ui-") || word.hasPrefix("expect-ui-"):
                return await uiStep(word, rest, in: window)
            case "quit":
                return false
            default:
                return fail("no step \(word)")
            }
            return true
        }

        /// The Settings window, once it's open.
        private var settingsWindow: NSWindow? {
            NSApp.windows.first { $0.identifier?.rawValue.contains("Settings") == true && $0 != window }
        }

        /// The reviewing slice's steps.
        private func review(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
            let words = rest.split(separator: " ").map(String.init)
            switch word {
            case "pull-patch":
                model.reviewing.patchFile = rest
            case "show":
                guard let showing = PullShowing(rawValue: rest) else { return fail("show wants description or changes") }
                model.reviewing.showing = showing
                if showing == .changes {
                    for _ in 0..<200 where !model.showsPullChanges && model.error == nil {
                        try? await Task.sleep(for: .milliseconds(50))
                    }
                    if !model.showsPullChanges { return fail("changes not shown: \(model.error ?? "no reason")") }
                }
                try? await Task.sleep(for: .seconds(0.3))
            case "note-in":
                guard let ink = NoteInk.allCases.first(where: { "\($0)" == words.first }),
                      let file = model.changes?.files.first(where: { !(model.changes?.viewed.contains($0.path) ?? true) }),
                      let line = file.lines.first(where: { $0.kind == .added })
                else { return fail("note-in wants an ink and an unviewed file with an added line") }
                await model.addNote(path: file.path, line: line, ink: ink, body: words.dropFirst().joined(separator: " "))
            case "select-note":
                guard let at = Int(rest), let notes = model.changes?.notes, notes.indices.contains(at - 1)
                else { return fail("no note \(rest)") }
                model.reviewing.selectedNote = notes[at - 1].id
            case "act":
                guard let note = model.selectedNote else { return fail("no note selected") }
                let action: NoteAction? = switch rest {
                case "resolve": .resolve
                case "promote": .promote
                case "delete": .delete
                default: NoteInk.allCases.first { "\($0)" == rest }.map(NoteAction.ink)
                }
                guard let action else { return fail("no action \(rest)") }
                await model.perform(action, on: note)
            case "viewed":
                guard let path = rest == "first" ? model.changes?.files.first?.path : rest
                else { return fail("no file to mark viewed") }
                await model.toggleViewed(path)
            case "review":
                model.openReview()
                try? await Task.sleep(for: .seconds(1))
            case "cancel-review":
                model.reviewing.composingReview = false
                try? await Task.sleep(for: .seconds(1))
            case "post-review":
                await model.postReview(summary: rest, verdict: .comment)
            case "sheet-shot":
                // The window's own sheet, or Settings' (Add Account).
                guard let sheet = window.attachedSheet ?? settingsWindow?.attachedSheet else {
                    return fail("no sheet to shoot")
                }
                sheet.contentView?.layoutSubtreeIfNeeded()
                sheet.display()
                try? await Task.sleep(for: .seconds(0.5))
                save(sheet, to: rest)
            case "dismiss-alert":
                model.reviewing.problem = nil
                try? await Task.sleep(for: .seconds(0.5))
            case "expect-files":
                let files = model.changes?.files.count ?? 0
                check(files == Int(rest), "\(files) files, expected \(rest)")
            case "expect-viewed":
                let viewed = model.changes?.viewed.count ?? 0
                check(viewed == Int(rest), "\(viewed) viewed, expected \(rest)")
            case "expect-note":
                guard let at = words.first.flatMap(Int.init), let notes = model.changes?.notes,
                      notes.indices.contains(at - 1)
                else { return fail("no note \(words.first ?? "")") }
                let note = notes[at - 1]
                let has = ["\(note.kind)", note.resolved ? "resolved" : "open",
                           note.promoted ? "promoted" : "unpromoted"]
                let wanted = words.dropFirst()
                check(wanted.allSatisfy(has.contains), "note \(at) is \(has.joined(separator: " ")), expected "
                    + wanted.joined(separator: " "))
            case "expect-draft":
                guard words.count == 2 else { return fail("expect-draft wants two counts") }
                switch await model.draft(summary: "Driven.", verdict: .comment) {
                case .success(let draft):
                    let got = "\(draft.comments.count) \(draft.folded)"
                    check(got == rest, "draft \(got), expected \(rest)")
                case .failure(let error): check(false, "no draft: \(error)")
                case nil: check(false, "no changes to draft a review of")
                }
            case "expect-sheet":
                let shown = window.attachedSheet != nil ? "shown" : "none"
                check(shown == rest, "sheet \(shown), expected \(rest)")
            case "expect-said":
                let said = model.reviewing.problem ?? model.reviewing.said ?? "nothing"
                check(said.contains(rest), "said \(said), expected \(rest)")
            default:
                return fail("no step \(word)")
            }
            return true
        }

        /// Types `keys`: characters one at a time, or one named key, after any of `ctrl-`, `opt-`, `shift-`, `cmd-`. A key
        /// with ⌘ or ⌃ is a key equivalent, offered to the menus and then the window, and said who took it.
        private func type(_ keys: String, in window: NSWindow) {
            var key = Substring(keys)
            var flags: NSEvent.ModifierFlags = []
            let prefixes: [(String, NSEvent.ModifierFlags)] = [
                ("ctrl-", .control), ("opt-", .option), ("shift-", .shift), ("cmd-", .command),
            ]
            while let (prefix, flag) = prefixes.first(where: { key.hasPrefix($0.0) && key.count > $0.0.count }) {
                flags.insert(flag)
                key = key.dropFirst(prefix.count)
            }
            func function(_ scalar: Int) -> String { String(Character(UnicodeScalar(scalar)!)) }
            let named: [String: (String, UInt16)] = [
                "return": ("\r", 36), "escape": ("\u{1b}", 53), "tab": ("\t", 48), "delete": ("\u{7f}", 51),
                "space": (" ", 49),
                "down": (function(NSDownArrowFunctionKey), 125), "up": (function(NSUpArrowFunctionKey), 126),
                "left": (function(NSLeftArrowFunctionKey), 123), "right": (function(NSRightArrowFunctionKey), 124),
            ]
            let strokes = named[String(key)].map { [$0] } ?? key.map { (String($0), UInt16(0)) }
            // The Mac marks an arrow key as a function key on the numeric pad, and menus match on that.
            if ["up", "down", "left", "right"].contains(String(key)) { flags.formUnion([.numericPad, .function]) }
            let equivalent = !flags.isDisjoint(with: [.command, .control])
            for (characters, code) in strokes {
                for type in [NSEvent.EventType.keyDown, .keyUp] {
                    guard let event = NSEvent.keyEvent(
                        with: type, location: .zero, modifierFlags: flags, timestamp: 0,
                        windowNumber: window.windowNumber, context: nil, characters: characters,
                        charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code)
                    else { continue }
                    if type == .keyDown && !equivalent && SingleKeys.route(event, in: window) {
                        // Taken as the app's key monitor takes a keystroke, before any view has it (`SingleKeys`).
                        say("\(keys) taken by the single keys")
                    } else if Driver.inForeground {
                        // As a keystroke arrives: key equivalents (a sheet's Escape and Return, the menus) first.
                        NSApp.sendEvent(event)
                    } else if !equivalent {
                        window.sendEvent(event)
                    } else if type == .keyDown {
                        // As the app does before a key reaches the menus (`CommandMenus.refreshBeforeKeys`).
                        CommandMenus.refresh()
                        let menu = NSApp.mainMenu?.performKeyEquivalent(with: event) == true
                        let taken = menu || window.performKeyEquivalent(with: event)
                        say(taken ? "\(keys) taken by the \(menu ? "menus" : "window")" : "no one took \(keys)")
                    }
                }
            }
        }

        func check(_ passed: Bool, _ what: String) {
            if !passed { failures += 1 }
            say("\(passed ? "ok" : "FAILED"): \(what)")
        }

        func fail(_ why: String) -> Bool {
            check(false, why)
            return false
        }

        func say(_ line: String) {
            FileHandle.standardError.write(Data("\(line)\n".utf8))
        }

        /// Says how tall each table's rows are, to tell a capture's mistakes from the layout's own.
        private func report(_ view: NSView?) {
            guard let view else { return }
            if let table = view as? NSTableView, table.numberOfRows > 0 {
                let heights = (0..<min(table.numberOfRows, 8)).map { Int(table.rect(ofRow: $0).height) }
                say("table at x \(Int(view.convert(view.bounds, to: nil).minX)): \(table.numberOfRows) rows, "
                    + "heights \(heights)")
            }
            view.subviews.forEach(report)
        }

        private func save(_ window: NSWindow, to path: String) {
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
    }
}
