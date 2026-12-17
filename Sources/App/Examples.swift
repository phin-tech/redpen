import AppKit
import SwiftUI

/// Made-up pull requests to try Red Pen on, as the GPUI app's examples: a second Red Pen, run with `REDPEN_EXAMPLES`,
/// over a database of its own in memory (`Core.examples`, `ffi/src/examples.rs`), so nothing done there is kept and
/// nothing reaches a Forge. The tours of Help run in it.
///
/// It's another instance of the app rather than another window of this one because the window, its menus and its
/// commands are all over one model: an instance of its own gives the made-up pull requests every one of them, as they
/// are, with no way to act on yours by mistake.
enum Examples {
    /// Whether this instance is the made-up one.
    static var running: Bool { ProcessInfo.processInfo.environment["REDPEN_EXAMPLES"] != nil }

    /// Its scratch folder, for the settings file and the agent's conversations, gone with the instance.
    static let folder: URL = {
        let folder = FileManager.default.temporaryDirectory
            .appending(path: "redpen-examples-\(ProcessInfo.processInfo.processIdentifier)")
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }()

    /// The guide to start once the window's up, as the instance was asked for.
    static var guide: Guide? {
        ProcessInfo.processInfo.environment["REDPEN_GUIDE"].flatMap(Guide.init(rawValue:))
    }

    /// Opens Red Pen over the made-up pull requests, taking `guide` there, or here if this is that Red Pen already.
    /// A driven run never starts another app; it says what it would have done.
    @MainActor static func open(guide: Guide?) {
        if running {
            if let guide { Guides.shared.start(guide) }
            return
        }
        if Driver.isDriving {
            Guides.shared.said = "would open the made-up pull requests\(guide.map { " for \($0.rawValue)" } ?? "")"
            return
        }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        configuration.activates = true
        var environment = ["REDPEN_EXAMPLES": "1"]
        if let guide { environment["REDPEN_GUIDE"] = guide.rawValue }
        configuration.environment = environment
        NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: configuration) { _, error in
            if let error { AppLog.shared.warning("the made-up pull requests didn’t open: \(error)") }
        }
    }
}

/// Along the foot of the made-up pull requests' window, so they're never taken for yours.
struct ExamplesBanner: View {
    var body: some View {
        if Examples.running {
            HStack(spacing: 8) {
                Image(systemName: "theatermasks")
                Text("Made-up pull requests: try anything, nothing here is kept or sent.")
                Button("Quit") { NSApp.terminate(nil) }
                    .controlSize(.small)
            }
            .font(.callout)
            .padding(.leading, 12)
            .padding(.trailing, 6)
            .padding(.vertical, 5)
            .background(.yellow.opacity(0.25), in: Capsule())
            .background(.regularMaterial, in: Capsule())
            .overlay(Capsule().strokeBorder(.separator))
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity)
            .background(.bar)
        }
    }
}
