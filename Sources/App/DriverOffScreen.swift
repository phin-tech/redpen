import AppKit

extension Driver {
    @MainActor private static var watching: [NSObjectProtocol] = []

    /// Keeps a hidden run's main window off every screen. Moved to far off, macOS still leaves an edge of it on the
    /// screen, and SwiftUI moves it back onto the screen as its content changes size, taking its sheets and dialogs
    /// with it, so it's see-through and put back each time it moves. A capture draws it whatever its alpha.
    @MainActor static func keepOffScreen(_ window: NSWindow) {
        window.alphaValue = 0
        window.ignoresMouseEvents = true
        hide(window)
        watching += [NSWindow.didMoveNotification, NSWindow.didResizeNotification].map { name in
            NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { note in
                guard let window = note.object as? NSWindow else { return }
                MainActor.assumeIsolated { hide(window) }
            }
        }
    }

    @MainActor private static func hide(_ window: NSWindow) {
        if window.frame.origin.x > -1_000 { window.setFrameOrigin(NSPoint(x: -20_000, y: -20_000)) }
    }
}
