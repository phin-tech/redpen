import AppKit
import Sparkle

/// In-place updates with Sparkle: reads `SUFeedURL` (`https://apps.phin.tech/redpen-native/appcast.xml`),
/// downloads the newer notarized zip, verifies its EdDSA signature (`SUPublicEDKey`), and replaces the app.
@MainActor
final class UpdateChecker {
    static let shared = UpdateChecker()

    private let channels = Channels()
    private lazy var controller = SPUStandardUpdaterController(
        startingUpdater: false, updaterDelegate: channels, userDriverDelegate: nil)

    /// The defaults key of the Settings toggle for beta updates.
    nonisolated static let betaKey = "betaUpdates"
    /// Whether this build is a beta (e.g. `0.1.0-beta.1`).
    nonisolated static let runningBeta = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)?
        .contains("-beta") ?? false

    var automaticChecks: Bool {
        get { controller.updater.automaticallyChecksForUpdates }
        set { controller.updater.automaticallyChecksForUpdates = newValue }
    }

    /// Starts Sparkle's scheduled checks in signed Release builds (skipped in debug and scripted drives).
    func start() {
        #if !DEBUG
        guard !Driver.isDriving, !Examples.running else { return }
        controller.startUpdater()
        #endif
    }

    /// Triggered from Red Pen › Check for Updates…
    func checkForUpdates() {
        #if DEBUG
        let alert = NSAlert()
        alert.messageText = "Updates are off in debug builds"
        alert.informativeText = "Sparkle only runs in Release builds."
        alert.runModal()
        #else
        controller.checkForUpdates(nil)
        #endif
    }
}

private final class Channels: NSObject, SPUUpdaterDelegate {
    func allowedChannels(for updater: SPUUpdater) -> Set<String> {
        let beta = UserDefaults.standard.object(forKey: UpdateChecker.betaKey) as? Bool ?? UpdateChecker.runningBeta
        return beta ? ["beta"] : []
    }
}
