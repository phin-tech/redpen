import AppKit
import SwiftUI

/// A command's key: a key equivalent and its modifiers, as a menu item has it.
struct CommandKey: Hashable, Sendable {
    let character: Character
    let modifiers: EventModifiers

    init(_ character: Character, _ modifiers: EventModifiers = .command) {
        self.character = character
        self.modifiers = modifiers
    }

    init(key: KeyEquivalent, _ modifiers: EventModifiers = .command) {
        self.init(key.character, modifiers)
    }

    var equivalent: KeyEquivalent { KeyEquivalent(character) }

    static func == (a: CommandKey, b: CommandKey) -> Bool { a.symbol == b.symbol }
    func hash(into hasher: inout Hasher) { hasher.combine(symbol) }

    /// As the Mac writes it: ⌃⌥⇧⌘ and the key.
    var symbol: String {
        Self.symbol(
            control: modifiers.contains(.control), option: modifiers.contains(.option),
            shift: modifiers.contains(.shift), command: modifiers.contains(.command),
            scalars: String(character).unicodeScalars.map(\.value))
    }

    /// A menu item's key, written as `symbol` writes a command's, so the two can be compared.
    static func describe(_ item: NSMenuItem) -> String {
        let mask = item.keyEquivalentModifierMask
        return symbol(
            control: mask.contains(.control), option: mask.contains(.option), shift: mask.contains(.shift),
            command: mask.contains(.command), scalars: item.keyEquivalent.unicodeScalars.map(\.value))
    }

    private static func symbol(control: Bool, option: Bool, shift: Bool, command: Bool, scalars: [UInt32]) -> String {
        let key = scalars.map { scalar -> String in
            switch scalar {
            // SwiftUI's delete is DEL; the menu item AppKit makes of it carries backspace.
            case 0x7F, 0x08: "⌫"
            case 0x0D, 0x03: "↩"
            case 0x1B: "⎋"
            case 0x20: "Space"
            case 0xF700: "↑"
            case 0xF701: "↓"
            case 0xF702: "←"
            case 0xF703: "→"
            default: UnicodeScalar(scalar).map { String($0).uppercased() } ?? "?"
            }
        }.joined()
        return (control ? "⌃" : "") + (option ? "⌥" : "") + (shift ? "⇧" : "") + (command ? "⌘" : "") + key
    }
}

/// The menu bar, as SwiftUI keeps it.
@MainActor
enum CommandMenus {
    /// What the menus' items read so that `refresh` can make SwiftUI draw them again: they read the model too, but a
    /// menu that hasn't changed isn't drawn again on its own.
    static let clock = Clock()

    @MainActor @Observable
    final class Clock {
        var tick = 0
    }

    /// Brings every menu's items up to date, as opening each would. SwiftUI redraws a menu bar item only when its menu
    /// opens, so without this a key equivalent meets the item as it was last drawn: dimmed, or with an old title.
    static func refresh() {
        clock.tick += 1
        func update(_ menu: NSMenu) {
            menu.delegate?.menuNeedsUpdate?(menu)
            menu.update()
            menu.items.compactMap(\.submenu).forEach(update)
        }
        NSApp.mainMenu?.items.compactMap(\.submenu).forEach(update)
    }

    /// Refreshes the menus before each key equivalent reaches them, for as long as the app runs.
    static func refreshBeforeKeys() {
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            if !event.modifierFlags.isDisjoint(with: [.command, .control]) {
                MainActor.assumeIsolated { refresh() }
            }
            return event
        }
    }
}
