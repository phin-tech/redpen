import AppKit
import SwiftUI

/// Keeps every window a hidden drive makes off every screen, not only the main one: Settings, Welcome, alerts, panels
/// and any window a step opens. Each window is checked before the run loop's drawing is committed and as it moves,
/// becomes key or is shown, and one found on a screen is made see-through and put off it. Off it as far as macOS
/// allows: it keeps a corner of a titled window on a screen, which is why see-through matters. Only the menu bar's own
/// windows and those already off screen are left alone. A capture draws a window whatever its alpha.
@MainActor
enum DriverWindows {
    private static var observer: CFRunLoopObserver?
    private static var watching: [NSObjectProtocol] = []
    /// The Welcome window `ui-welcome` made, kept while it's shown.
    static var drivenWelcome: NSWindow?

    static func install() {
        guard Driver.isDriving, !Driver.inForeground, observer == nil else { return }
        // Window tabs would put a window beside the main one's frame, on screen; the kept tabs are in the window.
        NSWindow.allowsAutomaticWindowTabbing = false
        // Before Core Animation commits (its observer's order is 2,000,000), so a window shown in this pass is
        // moved in the same commit.
        let made = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 1_000_000) {
            _, _ in MainActor.assumeIsolated { sweep() }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), made, .commonModes)
        observer = made
        watching = [NSWindow.didUpdateNotification, NSWindow.didBecomeKeyNotification,
                    NSWindow.didMoveNotification, NSWindow.didResizeNotification,
                    NSWindow.didChangeOcclusionStateNotification].map { name in
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { note in
                guard let window = note.object as? NSWindow else { return }
                MainActor.assumeIsolated { hide(window) }
            }
        }
        sweep()
    }

    static func sweep() {
        for window in NSApp.windows { hide(window) }
    }

    /// Off screen, unless it's the menu bar's or already off every screen.
    static func hide(_ window: NSWindow) {
        guard !Driver.inForeground, window.level < .statusBar,
              !String(describing: type(of: window)).contains("StatusBar") else { return }
        guard NSScreen.screens.contains(where: { $0.frame.intersects(window.frame) }) else { return }
        // Already see-through and as far off as macOS lets it go: left alone, so a window being worked in isn't
        // moved again with every pass.
        if window.alphaValue == 0 && window.frame.minX < -1_000 { return }
        if window.attachedSheet == nil, window.sheetParent == nil, !(window is NSPanel) || window.parent == nil {
            window.alphaValue = 0
        }
        window.ignoresMouseEvents = true
        window.setFrameOrigin(NSPoint(x: -20_000, y: -20_000 + window.frame.height))
    }

    /// Welcome, in a window of the drive's own made off screen, so it's never ordered onto one as the scene's is.
    static func welcome(_ model: AppModel) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: -20_000, y: -20_000, width: 620, height: 520),
                              styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = "Welcome to Red Pen"
        window.identifier = NSUserInterfaceItemIdentifier("welcome-driven")
        window.isReleasedWhenClosed = false
        window.ignoresMouseEvents = true
        window.contentView = NSHostingView(rootView: WelcomeView(model: model))
        window.setFrameOrigin(NSPoint(x: -20_000, y: -20_000))
        window.orderBack(nil)
        return window
    }
}
