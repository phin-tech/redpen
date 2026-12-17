import AppKit
import SwiftUI

/// Where a command's menu is in the menu bar. Red Pen's own menus are made whole; the rest are SwiftUI's groups in the
/// system's menus, which is where the items are put.
enum MenuSpot: String, CaseIterable {
    /// The app menu, after Settings.
    case app
    /// File, in place of New.
    case file
    /// Edit, after the text editing items.
    case edit
    /// View, after the toolbar's items: at its top.
    case viewTop
    /// View, after Show Sidebar.
    case view
    case pullRequest
    case go
    case ask
    case changes
    /// Help, in place of the system's item, which has no help book to open.
    case help

    /// The menu's title, as the palette shows where a command is.
    var title: String {
        switch self {
        case .app: "Red Pen"
        case .file: "File"
        case .edit: "Edit"
        case .viewTop, .view: "View"
        case .pullRequest: "Pull Request"
        case .go: "Go"
        case .ask: "Ask"
        case .changes: "Changes"
        case .help: "Help"
        }
    }

    /// The title of its menu in the menu bar, which for the app menu is the app's name.
    var barTitle: String {
        self == .app ? ProcessInfo.processInfo.processName : title
    }
}

/// Where a command is in its menu: the section (divided from the next by a line), and the submenu it's in, if any, with
/// its own sections.
struct MenuPlace {
    let spot: MenuSpot
    var section = 0
    var submenu: String?
    var subsection = 0
}

/// What a command acts on, read when it runs: the window's model and, for a row's own menu, the row or file or Saved
/// Search that was clicked. Nothing here is kept from when a menu was drawn.
@MainActor
struct CommandContext {
    let model: AppModel
    var row: PullRow?
    var file: String?
    var search: String?
    /// Whether it's the palette asking, which is over the window it acts on.
    var fromPalette = false

    /// Whether the main window has the keys, so a command acting on its rows can run: not while Settings or a sheet
    /// has them, where ⌘⌫ means something else, nor while the palette's field does. A row's own menu is the window's.
    var windowReady: Bool {
        if row != nil || file != nil || search != nil { return true }
        if model.palette.shown && !fromPalette { return false }
        // A hidden run's app is never active, so nothing has the keys; its steps stand in for the window's.
        if Driver.isDriving && !Driver.inForeground { return true }
        return NSApp.keyWindow.map { $0 === CommandActions.window } ?? false
    }

    /// The clicked row, else the one selected now.
    var pull: PullRow? { row ?? model.pull }

    /// Whether the changes shown are the open Local Changes' or the selected pull request's.
    var showsChanges: Bool {
        switch model.destination {
        case .local(let folder): model.changes?.folder == folder
        default: model.showsPullChanges
        }
    }

    /// The note selected in the changes shown.
    var note: DiffNote? { showsChanges ? model.selectedNote : nil }

    /// The clicked file, else the file of what's selected in the changes shown.
    var targetFile: String? { file ?? (showsChanges ? model.reviewing.currentFile : nil) }

    /// Whether a pull request is selected in a list, rather than Local Changes or a Plan being shown.
    var pullInList: Bool {
        if case .local = model.destination { return false }
        if case .plan = model.destination { return false }
        return model.pull != nil
    }

    /// The Saved Search clicked, else the one shown.
    var savedSearch: String? {
        if let search { return search }
        if case .search(let name) = model.destination { return name }
        return nil
    }

    /// Whether the checks shown are the selected pull request's.
    var showsChecks: Bool {
        model.reviewing.showing == .checks && model.checks.key == model.pull?.key && model.pull != nil
    }
}

/// One thing the app can do, by a stable id: in a menu with its key, and in the command palette.
@MainActor
struct AppCommand: Identifiable {
    /// Stable, as `pull.snooze-later`: recent commands are kept by it.
    let id: String
    /// What the menu and the palette call it when nothing makes it say more.
    let name: String
    let place: MenuPlace
    var key: CommandKey?
    /// Other words the palette finds it by.
    var keywords: [String] = []
    /// Whether it's in a pull request row's own menu, as well as the menu bar.
    var inRowMenu = false
    /// Its picture in a row's menu, an SF Symbol.
    var symbol: String?
    /// Whether it acts on what the main window shows, beyond the Pull Request and Changes menus, whose commands all do.
    var windowBound = false
    /// Its title where it changes with what it acts on (Resolve Note or Reopen Note).
    var title: (CommandContext) -> String? = { _ in nil }
    /// Whether it's there at all: a Saved Search slot with no Saved Search isn't.
    var isShown: (CommandContext) -> Bool = { _ in true }
    var isEnabled: (CommandContext) -> Bool = { _ in true }
    /// A tick beside it, for one that turns something on and off.
    var isOn: ((CommandContext) -> Bool)?
    let run: (CommandContext) -> Void

    func title(in context: CommandContext) -> String { title(context) ?? name }

    /// Where it is, as the palette shows it: `Pull Request › Snooze`.
    var path: String {
        [place.spot.title, place.submenu].compactMap(\.self).joined(separator: " › ")
    }

    /// Whether it acts on what the main window shows, and so runs only while that window has the keys.
    var needsWindow: Bool { windowBound || place.spot == .pullRequest || place.spot == .changes }

    /// Whether it can be run now, which `perform` asks again as it runs.
    func available(in context: CommandContext) -> Bool {
        isShown(context) && isEnabled(context) && (!needsWindow || context.windowReady)
    }

    /// Runs it, if it can be run now: what it acts on is looked up at this moment, whenever it was drawn.
    func perform(in context: CommandContext) {
        guard available(in: context) else {
            FileHandle.standardError.write(Data("command \(id) not run: not available now\n".utf8))
            return
        }
        CommandHistory.shared.ran(id)
        run(context)
    }
}

/// The commands run lately, newest first, so the palette can offer them first. A driven run keeps them only while it
/// runs, since it runs as the same app as Sam's.
@MainActor @Observable
final class CommandHistory {
    static let shared = CommandHistory()
    private static let key = "recentCommands"
    private(set) var recent: [String]

    private init() {
        recent = Driver.isDriving ? [] : UserDefaults.standard.stringArray(forKey: Self.key) ?? []
    }

    func ran(_ id: String) {
        recent.removeAll { $0 == id }
        recent.insert(id, at: 0)
        recent = Array(recent.prefix(20))
        if !Driver.isDriving { UserDefaults.standard.set(recent, forKey: Self.key) }
    }
}
