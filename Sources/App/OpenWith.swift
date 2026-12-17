import AppKit
import SwiftUI

// Open With: your own commands from `[[open_with]]` in the settings file, run on the selected pull request's folder or
// the open Local Changes' clone (`ffi/src/open_with.rs`). The first nine are Pull Request › Open With, ⌃⇧1 to ⌃⇧9, as
// the Saved Searches are ⌘1 to ⌘9.

extension AppCommands {
    /// The command in `slot` (from 1), if there's one there.
    private static func openWith(_ context: CommandContext, _ slot: Int) -> OpenWithRow? {
        let commands = context.model.around.openWith
        return commands.count >= slot ? commands[slot - 1] : nil
    }

    /// Whether there's something to open: a pull request, or the open Local Changes.
    private static func canOpen(_ context: CommandContext) -> Bool {
        if case .local = context.model.destination { return context.row == nil }
        return context.pull != nil
    }

    private static let openWithPlace = MenuPlace(spot: .pullRequest, section: 3, submenu: "Open With")

    static let openWith: [AppCommand] = (1...9).map { slot in
        AppCommand(id: "open.with-\(slot)", name: "Command \(slot)", place: openWithPlace,
                   key: CommandKey(Character("\(slot)"), [.control, .shift]), keywords: ["open with", "run", "terminal"],
                   inRowMenu: true, title: { openWith($0, slot)?.label }, isShown: { openWith($0, slot) != nil },
                   isEnabled: { canOpen($0) }) { context in
            context.model.around.open(slot: slot, context)
        }
    } + [
        AppCommand(id: "open.with-settings", name: "Add a Command…",
                   place: MenuPlace(spot: .pullRequest, section: 3, submenu: "Open With", subsection: 1),
                   keywords: ["open with", "settings", "terminal", "editor"], inRowMenu: true) { context in
            context.model.preferences.pane = .reviewing
            CommandActions.openSettings?()
        },
    ]
}

extension Around {
    /// Runs the command in `slot` on what the window shows: the clicked or selected pull request, or the open Local
    /// Changes. A scripted run runs only the harmless command its own step put there, never one of yours, and never
    /// fetches a Repository Copy.
    func open(slot: Int, _ context: CommandContext) {
        guard let engine, openWith.count >= slot else { return }
        let command = openWith[slot - 1]
        if Driver.isDriving && command.name != Around.drivenCommand {
            tell(open: "A scripted run only runs its own command, not “\(command.label)”.")
            return
        }
        let model = context.model
        let local: String? = if case .local(let folder) = model.destination, context.row == nil { folder } else { nil }
        let key = local == nil ? context.pull?.key : nil
        guard local != nil || key != nil else { return }
        let fetch = !Driver.refusesForge
        lastSaid = "running \(command.label)…"
        AppLog.shared.info("Open With \(command.label) on \(local ?? key ?? "")")
        Task {
            do {
                let said = if let local {
                    try await engine.openLocal(slot, local)
                } else {
                    try await engine.openPull(slot, key ?? "", fetch: fetch)
                }
                lastSaid = said
                AppLog.shared.info(said)
            } catch {
                tell(open: said(error))
            }
        }
    }

    /// The name of the command a scripted run puts in its copy's settings: the only one it may run.
    static let drivenCommand = "Driven Echo"

    private func tell(open said: String) {
        notice = said
        lastSaid = said
        AppLog.shared.warning(said)
    }

    func loadOpenWith() async {
        guard let engine else { return }
        openWith = await engine.openWithCommands()
    }

    func addOpenWith(_ row: OpenWithRow) async {
        guard let engine else { return }
        do {
            try await engine.addOpenWith(row)
        } catch {
            notice = said(error)
        }
        await loadOpenWith()
    }

    func removeOpenWith(at index: Int) async {
        guard let engine else { return }
        do {
            try await engine.removeOpenWith(UInt32(index))
        } catch {
            notice = said(error)
        }
        await loadOpenWith()
    }
}

extension Engine {
    @concurrent func openWithCommands() async -> [OpenWithRow] {
        core.openWithCommands()
    }

    @concurrent func addOpenWith(_ row: OpenWithRow) async throws {
        try core.addOpenWith(name: row.name, command: row.command, login: row.login)
    }

    @concurrent func removeOpenWith(_ at: UInt32) async throws {
        try core.removeOpenWith(at: at)
    }

    /// Runs a command on Local Changes; it may take a few seconds to say whether it failed.
    @concurrent func openLocal(_ slot: Int, _ folder: String) async throws -> String {
        try core.openLocalWith(slot: UInt32(slot), folder: folder)
    }

    @concurrent func openPull(_ slot: Int, _ key: String, fetch: Bool) async throws -> String {
        try core.openPullWith(slot: UInt32(slot), key: key, fetch: fetch)
    }
}
