import AppKit
import QuartzCore

extension Driver.Probe {
    /// `time-redraw <select|show|all> <n>`: makes a change `n` times and says how long the window took to lay out and
    /// draw after each one, so a slow redraw can be found and checked when it's fixed.
    func timeRedraw(_ rest: String, in window: NSWindow) async -> Bool {
        let words = rest.split(separator: " ").map(String.init)
        let what = words.first ?? "select"
        let count = words.count > 1 ? Int(words[1]) ?? 10 : 10
        var times: [Double] = []
        let keys = model.visibleSections.flatMap(\.pulls).map(\.key)
        guard !keys.isEmpty else { return fail("no rows") }
        for index in 0..<count {
            let start = CACurrentMediaTime()
            switch what {
            case "select": model.selectedPull = keys[index % keys.count]
            case "show": model.reviewing.showing = index.isMultiple(of: 2) ? .changes : .description
            case "nothing": break
            case "checks": model.reviewing.showing = index.isMultiple(of: 2) ? .checks : .description
            case "resize":
                // As a live resize steps: a few points wider or narrower each frame.
                var frame = window.frame
                frame.size.width += index.isMultiple(of: 2) ? 24 : -24
                window.setFrame(frame, display: true)
            default: return fail("time-redraw select|show|resize <n>")
            }
            // From the change until the run loop has gone round three times: SwiftUI updates, lays out and draws in
            // the first, at the end of the turn that made the change, as it does after a key.
            for _ in 0..<3 {
                await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
                    RunLoop.main.perform(inModes: [.common]) { done.resume() }
                }
            }
            times.append((CACurrentMediaTime() - start) * 1000)
            try? await Task.sleep(for: .milliseconds(what == "resize" ? 16 : 150))
        }
        let sorted = times.sorted()
        say(String(format: "%@ ×%d: median %.1f ms, worst %.1f ms, all %@", what, count, sorted[sorted.count / 2],
                   sorted.last ?? 0, times.map { String(format: "%.0f", $0) }.joined(separator: " ")))
        return true
    }
}
