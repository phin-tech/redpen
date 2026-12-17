import AppKit
import Synchronization

/// Two ways a scripted run can go beyond a hidden one.
///
/// - `REDPEN_FOREGROUND=1`: the window is on screen and the app active, so the keys SwiftUI handles itself, and menus
///   that follow the key window, can be checked. Forge calls are still refused.
/// - `REDPEN_LIVE=1`: Forge calls are allowed once `live-check` has found that the only Account is the sandbox's
///   (`REDPEN_LIVE_ACCOUNT`, `host/login`), and writes only to the sandbox repository (`REDPEN_LIVE_REPO`,
///   `owner/name`), since refreshing lists the Account's real pull requests too. `live-account` adds that Account to
///   an empty data folder. Run it through `scripts/live`, never on a copy of Sam's data.
extension Driver {
    static var inForeground: Bool { ProcessInfo.processInfo.environment["REDPEN_FOREGROUND"] == "1" }
    static var wantsLive: Bool { ProcessInfo.processInfo.environment["REDPEN_LIVE"] == "1" }

    /// The one Account a live run may have, as `host/login`, and the one repository it may write to.
    static var liveAccount: String? { ProcessInfo.processInfo.environment["REDPEN_LIVE_ACCOUNT"] }
    static var liveRepo: String? { ProcessInfo.processInfo.environment["REDPEN_LIVE_REPO"] }

    /// Set once `live-check` has seen the sandbox's Account alone; never set without `REDPEN_LIVE`.
    static let liveChecked = Atomic<Bool>(false)

    /// Whether a Forge read is refused: in every scripted run but a live one whose Accounts were checked.
    /// The made-up pull requests' engine answers from them and refuses the rest (`ffi/src/examples.rs`).
    static var refusesForge: Bool { isDriving && !Examples.running && !liveChecked.load(ordering: .acquiring) }

    /// Whether a write to `repo` is refused: as a read is, and in a live run anywhere but the sandbox repository.
    static func refusesWrite(to repo: String) -> Bool {
        refusesForge || (isDriving && repo != liveRepo)
    }

    /// The repository in a pull request's key, `account:owner/name#number`.
    static func repo(ofKey key: String) -> String {
        let afterAccount = key.split(separator: ":", maxSplits: 1).last.map(String.init) ?? key
        return String(afterAccount.split(separator: "#").first ?? "")
    }
}

extension Driver.Probe {
    /// Puts the window on screen and the app in front, for a foreground run.
    func comeForward(_ window: NSWindow) {
        window.ignoresMouseEvents = false
        window.center()
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
    }

    /// `expect-menu <on|off> <item title>`: whether a menu bar item is enabled, after the menus have been brought up
    /// to date as they would be when opened. Only meaningful in the foreground, where menus follow the key window.
    func expectMenu(_ rest: String) -> Bool {
        let words = rest.split(separator: " ", maxSplits: 1).map(String.init)
        guard words.count == 2, ["on", "off"].contains(words[0]) else { return fail("expect-menu <on|off> <title>") }
        func find(_ menu: NSMenu) -> NSMenuItem? {
            menu.update()
            for item in menu.items {
                if item.title == words[1] { return item }
                if let sub = item.submenu, let found = find(sub) { return found }
            }
            return nil
        }
        guard let menu = NSApp.mainMenu, let item = find(menu) else { return fail("no menu item \(words[1])") }
        let state = item.isEnabled ? "on" : "off"
        check(state == words[0], "\(words[1]) is \(state), expected \(words[0])")
        return true
    }

    /// `menu-dump <menu title>`: every item of a menu bar menu, enabled or not, after the menus are brought up to date.
    func menuDump(_ title: String) -> Bool {
        guard let menu = NSApp.mainMenu?.items.first(where: { $0.title == title })?.submenu else {
            return fail("no menu \(title); menus: \(NSApp.mainMenu?.items.map(\.title) ?? [])")
        }
        // As opening it would: SwiftUI may bring a menu up to date only then.
        menu.delegate?.menuNeedsUpdate?(menu)
        menu.update()
        say("delegate \(menu.delegate.map { "\(type(of: $0))" } ?? "none")")
        for item in menu.items where !item.isSeparatorItem {
            say("  \(item.isEnabled ? "on " : "off") \(item.title) \(item.keyEquivalentModifierMask.rawValue):\(item.keyEquivalent)")
        }
        return true
    }

    /// `app-state`: whether the app is active, and which window and view have the keys.
    func appState() -> Bool {
        let key = NSApp.keyWindow
        say("active \(NSApp.isActive), key window \(key.map { "\(type(of: $0)) \($0.title)" } ?? "none"), "
            + "first responder \(key?.firstResponder.map { "\(type(of: $0))" } ?? "none")")
        return true
    }

    /// The `live-…` steps.
    func liveStep(_ word: String, _ rest: String) async -> Bool {
        guard Driver.wantsLive else { return fail("\(word) needs REDPEN_LIVE=1 (scripts/live)") }
        guard let engine = model.engine else { return fail("no engine") }
        switch word {
        case "live-account":
            // Only into a folder with no Accounts, so a copy of Sam's data can never gain one and go live.
            guard let accounts = try? await engine.accounts(), accounts.isEmpty else {
                return fail("live-account wants a data folder with no Accounts")
            }
            do {
                let added: AccountRow
                if Driver.liveAccount?.hasPrefix("github.com/") == true {
                    added = try await engine.addGhAccount()
                } else {
                    guard let token = ProcessInfo.processInfo.environment["REDPEN_LIVE_TOKEN"], !token.isEmpty,
                          let host = Driver.liveAccount?.split(separator: "/").first
                    else { return fail("no REDPEN_LIVE_TOKEN or REDPEN_LIVE_ACCOUNT") }
                    added = try await engine.addAccount(.forgejo, String(host), token)
                }
                say("added \(added.login)@\(added.host)")
            } catch {
                return fail("couldn't add the sandbox Account: \(error)")
            }
        case "live-check":
            guard let want = Driver.liveAccount, let repo = Driver.liveRepo, !repo.isEmpty else {
                return fail("live-check wants REDPEN_LIVE_ACCOUNT and REDPEN_LIVE_REPO")
            }
            guard let accounts = try? await engine.accounts(), !accounts.isEmpty else { return fail("no Accounts") }
            guard accounts.allSatisfy({ "\($0.host)/\($0.login)" == want }) else {
                return fail("an Account isn't \(want): staying offline")
            }
            Driver.liveChecked.store(true, ordering: .releasing)
            say("live: reads as \(want), writes to \(repo) only")
        case "live-expect-refused", "live-expect-allowed":
            // Asks the guard about a repository without writing to it.
            let refused = Driver.refusesWrite(to: rest)
            check(refused == (word == "live-expect-refused"), "writes to \(rest) \(refused ? "refused" : "allowed")")
        default:
            return fail("no step \(word)")
        }
        return true
    }
}
