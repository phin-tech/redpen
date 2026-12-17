import AppKit
import Carbon.HIToolbox
import os
import SwiftUI

// The app around the window: its log and crash reports, the shortcut that brings it forward from any app, the links
// macOS hands it, the `redpen` command and skill, and running Hooks. Open With is `OpenWith.swift`; their Settings are
// `AroundSettings.swift`.

// MARK: The log

/// The app's log: the system's (`os.Logger`, subsystem `tech.phin.redpen.native`), and a file in
/// `~/Library/Logs/tech.phin.redpen.native/` that can be read or sent without Console. A scripted run keeps its log in
/// its copy of the data, so it never adds to yours or announces a crash at your next launch.
final class AppLog: LogSink, Sendable {
    static let shared = AppLog()

    /// Where the log and crash reports are kept.
    static let folder: URL = {
        let environment = ProcessInfo.processInfo.environment
        if environment["REDPEN_STEPS"] != nil, let data = environment["REDPEN_DATA"] {
            return URL(filePath: data).appending(path: "Logs")
        }
        return URL.libraryDirectory.appending(path: "Logs/tech.phin.redpen.native")
    }()

    /// Where macOS writes its reports of the app's crashes; a scripted run's are in its copy of the data.
    static let diagnostics: URL = {
        let environment = ProcessInfo.processInfo.environment
        if environment["REDPEN_STEPS"] != nil, let data = environment["REDPEN_DATA"] {
            return URL(filePath: data).appending(path: "DiagnosticReports")
        }
        return URL.libraryDirectory.appending(path: "Logs/DiagnosticReports")
    }()

    /// A log past this size is moved aside to `redpen.log.1`, so it never grows without end.
    private static let largest = 5_000_000

    private let logger = Logger(subsystem: "tech.phin.redpen.native", category: "app")
    private let queue = DispatchQueue(label: "tech.phin.redpen.native.log")
    let file = AppLog.folder.appending(path: "redpen.log")

    func info(_ message: String) { log(level: .info, message: message) }
    func warning(_ message: String) { log(level: .warning, message: message) }

    func log(level: LogLevel, message: String) {
        switch level {
        case .info: logger.info("\(message, privacy: .public)")
        case .warning: logger.warning("\(message, privacy: .public)")
        case .error: logger.error("\(message, privacy: .public)")
        }
        let line = "\(Date.now.formatted(.iso8601)) \(level) \(message)\n"
        let file = file
        queue.async {
            let manager = FileManager.default
            try? manager.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            if let size = try? manager.attributesOfItem(atPath: file.path)[.size] as? Int, size > Self.largest {
                let older = file.appendingPathExtension("1")
                try? manager.removeItem(at: older)
                try? manager.moveItem(at: file, to: older)
            }
            if let handle = try? FileHandle(forWritingTo: file) {
                handle.seekToEndOfFile()
                handle.write(Data(line.utf8))
                try? handle.close()
            } else {
                try? Data(line.utf8).write(to: file)
            }
        }
    }

    /// Waits for the lines said so far to be written, for a check that reads the file.
    func flush() { queue.sync {} }
}

// MARK: The shortcut from any app

/// The shortcut that brings the app forward from any app, registered with Carbon's `RegisterEventHotKey`, which needs no
/// permission to listen to keys.
@MainActor
final class GlobalHotkey {
    static let shared = GlobalHotkey()
    /// What a press does: brings the window forward.
    var onPress: () -> Void = {}
    private var registered: EventHotKeyRef?
    private var handler: EventHandlerRef?

    /// Registers `hotkey` in place of the one before. Gives the Carbon status: `noErr`, or why it isn't free.
    @discardableResult
    func register(_ hotkey: Hotkey) -> OSStatus {
        unregister()
        installHandler()
        var modifiers: UInt32 = 0
        if hotkey.command { modifiers |= UInt32(cmdKey) }
        if hotkey.option { modifiers |= UInt32(optionKey) }
        if hotkey.control { modifiers |= UInt32(controlKey) }
        if hotkey.shift { modifiers |= UInt32(shiftKey) }
        // "RPNv", so the handler knows it's this app's.
        let id = EventHotKeyID(signature: 0x5250_4E76, id: 1)
        var made: EventHotKeyRef?
        let status = RegisterEventHotKey(hotkey.keyCode, modifiers, id, GetApplicationEventTarget(), 0, &made)
        if status == noErr { registered = made }
        return status
    }

    func unregister() {
        if let registered { UnregisterEventHotKey(registered) }
        registered = nil
    }

    var isRegistered: Bool { registered != nil }

    private func installHandler() {
        guard handler == nil else { return }
        var pressed = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
            // Carbon calls this on the main thread, as it dispatches the event.
            MainActor.assumeIsolated { GlobalHotkey.shared.onPress() }
            return noErr
        }, 1, &pressed, nil, &handler)
    }

    /// Why `status` didn't register, in words.
    static func said(_ status: OSStatus) -> String {
        status == eventHotKeyExistsErr
            ? "It’s taken by another app (Red Pen, if it’s running, uses the same setting)."
            : "macOS wouldn’t register it (\(status))."
    }
}

// MARK: The state

/// What the app around the window keeps: a crash to tell of, what a link or Open With came to, the shortcut, the
/// command line's state and Open With's commands.
@MainActor @Observable
final class Around {
    /// The window's model, for what arrives from AppKit: links, and the shortcut.
    @ObservationIgnored static weak var model: AppModel?
    /// Links that came before the window's model was made.
    @ObservationIgnored private static var waiting: [URL] = []
    /// Opens the main window, from its environment, so the shortcut and links can bring it back when it's closed.
    @ObservationIgnored var openWindow: (() -> Void)?
    @ObservationIgnored private var launched = false

    /// The newest crash report not told of yet, shown in an alert over the window.
    var crashReport: String?
    /// What went wrong with a link or Open With, shown in an alert over the window.
    var notice: String?
    /// What the last link, Open With or install came to, for Settings and checks.
    var lastSaid: String?

    var hotkeyText = ""
    var hotkey: Hotkey?
    var hotkeyProblem: String?
    var recordingHotkey = false

    var cli: CliState?
    var cliWorking = false
    /// Red Pen's binary, which the command links to; a scripted run can name one.
    var binaryOverride: String?

    var openWith: [OpenWithRow] = []
    var hooksPath = ""
    var hooksListed: String = ""

    let engine: Engine?

    init(engine: Engine?) {
        self.engine = engine
    }

    /// Red Pen's CLI/MCP binary: an override (drives), `REDPEN_BINARY`, or the helper bundled inside this app.
    var binary: String? {
        if let binaryOverride { return binaryOverride }
        if let env = ProcessInfo.processInfo.environment["REDPEN_BINARY"], !env.isEmpty { return env }
        let bundled = Bundle.main.bundleURL.appending(path: "Contents/Helpers/redpen").path(percentEncoded: false)
        return FileManager.default.isExecutableFile(atPath: bundled) ? bundled : nil
    }

    /// The home folder the command line is installed in: yours, or a scripted run's copy.
    var home: String {
        if Driver.isDriving, let data = ProcessInfo.processInfo.environment["REDPEN_DATA"] {
            return URL(filePath: data).appending(path: "home").path
        }
        return NSHomeDirectory()
    }

    // MARK: Launch

    /// Early in the launch, before any window: the log and the engine's crash reports.
    static func launching() {
        setLogSink(sink: AppLog.shared)
        installCrashReports(folder: AppLog.folder.path)
        AppLog.shared.info("launched \(Bundle.main.bundleURL.path), data \(ProcessInfo.processInfo.environment["REDPEN_DATA"] ?? "none")")
    }

    /// Once the window's up: a crash last time is told of, Hooks are turned on and the shortcut registered. A scripted
    /// run turns on no Hooks and registers no shortcut, since both are yours.
    func launch(_ model: AppModel) async {
        guard !launched else { return }
        launched = true
        Around.model = model
        GlobalHotkey.shared.onPress = { [weak self] in self?.bringForward() }
        let logs = AppLog.folder.path
        let diagnostics = AppLog.diagnostics.path
        let process = ProcessInfo.processInfo.processName
        crashReport = await Task.detached {
            unseenCrashReport(logs: logs, diagnostics: diagnostics, process: process)
        }.value
        if let crashReport { AppLog.shared.warning("told of the crash report \(crashReport)") }
        await engine?.setHooksOn(!Driver.isDriving)
        await loadHotkey(register: !Driver.isDriving && !Examples.running)
        await loadOpenWith()
        announce()
        let waiting = Around.waiting
        Around.waiting = []
        for url in waiting { await follow(url, outside: true, in: model) }
    }

    /// Says Red Pen is here to the other apps on this Mac, with Red Pen's own binary as the server they give their
    /// agents, as the old app does at launch. Not while showing made-up pull requests, nor in a scripted run unless
    /// it's given a folder of its own (`REDPEN_APPS`), which leave nothing behind; and not without the binary.
    func announce(as program: String? = AgentModel.redpenBinary) {
        let ownFolder = ProcessInfo.processInfo.environment["REDPEN_APPS"] != nil
        guard !Examples.running, !Driver.isDriving || ownFolder, let program else { return }
        do {
            try announceApp(program: program)
            AppLog.shared.info("announced to the other apps, as \(program)")
            lastSaid = "announced"
        } catch {
            AppLog.shared.warning(said(error))
        }
    }

    /// Shows the main window and brings the app forward, as the shortcut and the menu bar extra do.
    func bringForward() {
        openWindow?()
        guard !Driver.isDriving else {
            lastSaid = "came forward"
            return
        }
        NSApp.activate()
    }

    func showCrashReport() {
        guard let crashReport else { return }
        self.crashReport = nil
        if Driver.isDriving {
            lastSaid = "would show \(crashReport)"
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: crashReport)])
    }

    // MARK: The shortcut

    func loadHotkey(register: Bool) async {
        guard let engine else { return }
        hotkeyText = await engine.hotkeyText()
        hotkey = readHotkey(text: hotkeyText)
        hotkeyProblem = hotkey == nil ? "“\(hotkeyText)” isn’t a shortcut." : nil
        guard register, let hotkey else { return }
        let status = GlobalHotkey.shared.register(hotkey)
        if status == noErr {
            AppLog.shared.info("the shortcut \(hotkey.said) brings Red Pen forward")
        } else {
            hotkeyProblem = GlobalHotkey.said(status)
            AppLog.shared.warning("the shortcut \(hotkey.said) isn’t free: \(status)")
        }
    }

    /// Keeps the shortcut typed in Settings, and registers it in place of the old one.
    func setHotkey(_ text: String) async {
        guard let engine else { return }
        do {
            try await engine.setHotkey(text)
            await loadHotkey(register: !Driver.isDriving)
        } catch {
            hotkeyProblem = said(error)
        }
    }

    // MARK: Links

    /// Opens what macOS asked to, once the window's model is there.
    static func open(_ urls: [URL]) {
        guard let model else {
            waiting += urls
            return
        }
        Task { for url in urls { await model.around.follow(url, outside: true, in: model) } }
    }

    /// How a link clicked in the Agent panel opens: Red Pen's own move around the app; the rest go where they would.
    func handle(_ url: URL, in model: AppModel) -> OpenURLAction.Result {
        guard url.scheme == "redpen" else { return .systemAction }
        Task { await follow(url, outside: false, in: model) }
        return .handled
    }

    /// Opens what `url` is to: from `outside` (macOS), a window, Settings or a pull request; else a note or lines of a
    /// diff, as the agent writes them.
    func follow(_ url: URL, outside: Bool, in model: AppModel) async {
        guard let engine else { return }
        let link: RedPenLink
        do {
            link = try await engine.readLink(url.absoluteString, outside: outside)
        } catch {
            notice = said(error)
            return
        }
        AppLog.shared.info("opening \(url.absoluteString)")
        switch link {
        case .window:
            bringForward()
            lastSaid = "window"
        case .settings:
            CommandActions.openSettings?()
            if !Driver.isDriving { NSApp.activate() }
            lastSaid = "settings"
        case .pull(let repo, let number, let key):
            bringForward()
            guard let key else {
                // As the old app does: one not in the lists is picked, which at worst lists it until it's
                // dismissed. It's picked by the link's own words, which keep the address's host; the sheet stays up
                // to say why, if it can't be.
                let named = url.absoluteString.components(separatedBy: "pull/").dropFirst().joined(separator: "pull/")
                model.picks = PickState(asking: true, text: named.removingPercentEncoding ?? "\(repo)#\(number)")
                await model.sendPick()
                lastSaid = "picking \(repo)#\(number)"
                return
            }
            select(key, in: model)
            lastSaid = "pull \(key)"
        case .note(let id, let subject, _, let path, let line, let oldSide):
            guard let subject else {
                tell("That’s a House note; it shows on the changes of any pull request in its repository.")
                return
            }
            if model.sections.contains(where: { $0.pulls.contains { $0.key == subject } }) {
                guard await showChanges(subject, in: model) else { return }
            } else if model.changes?.subject.key != subject || model.changes?.folder == nil {
                tell("That note is on changes that aren’t open: open them first.")
                return
            }
            // Where the note is now, which the code it's on may have moved, else where it was written.
            let note = model.changes?.notes.first { $0.id == id }
            model.reviewing.selectedNote = note?.id
            if let line = note?.line ?? line {
                model.jumpToLine = LinePlace(path: note?.path ?? path, line: line, oldSide: note?.oldSide ?? oldSide)
            } else {
                model.jumpToFile = path
            }
            lastSaid = "note \(id)"
        case .lines(let repo, let number, let key, let path, let start, _, let oldSide):
            guard let key else {
                tell("\(repo)#\(number) isn’t in your lists.")
                return
            }
            guard await showChanges(key, in: model) else { return }
            if let start {
                model.jumpToLine = LinePlace(path: path, line: start, oldSide: oldSide)
            } else {
                model.jumpToFile = path
            }
            lastSaid = "lines \(path):\(start.map(String.init) ?? "file")"
        case .local(let folder):
            bringForward()
            model.open(folder: folder)
            lastSaid = "local \(folder)"
        case .plan(let id):
            bringForward()
            await model.openPlan(id: id)
            lastSaid = "plan \(id)"
        case .nothing(let why):
            tell("Nothing to open: \(why).")
        }
    }

    private func tell(_ said: String) {
        notice = said
        lastSaid = said
        AppLog.shared.warning(said)
    }

    /// Selects the pull request `key`, in the Place shown if it's there, else in Everything.
    private func select(_ key: String, in model: AppModel) {
        if case .local = model.destination { model.destination = .place(.everything) }
        if !model.visibleSections.contains(where: { $0.pulls.contains { $0.key == key } }) {
            model.destination = .place(.everything)
            model.search = ""
        }
        model.selectedPull = key
    }

    /// Shows the changes of the pull request `key`, and waits for them. False, and said why, if they didn't come.
    private func showChanges(_ key: String, in model: AppModel) async -> Bool {
        select(key, in: model)
        // An error left from before isn't this load's.
        model.error = nil
        model.reviewing.showing = .changes
        for _ in 0..<300 where !(model.showsPullChanges && model.changes?.subject.pull == key) {
            if model.error != nil { break }
            try? await Task.sleep(for: .milliseconds(50))
        }
        guard model.showsPullChanges else {
            tell("The changes didn’t open: \(model.error ?? "they took too long").")
            return false
        }
        // The diff makes its rows again each time the changes are read (their notes and tour come after), which loses
        // a line selected before; so the line waits until they've stopped changing.
        var version = model.changes?.version
        for _ in 0..<20 {
            try? await Task.sleep(for: .milliseconds(600))
            if model.changes?.version == version && !model.loading { break }
            version = model.changes?.version
        }
        return true
    }

    // MARK: The command line

    func loadCli() async {
        guard let binary else {
            cli = nil
            return
        }
        let home = home
        cli = await Task.detached { cliState(binary: binary, home: home) }.value
    }

    /// What the user can install from Settings › General or the app menu.
    enum InstallTarget: Sendable {
        case command
        case skill
        case herdrMod
    }

    /// Installs the command, the skill, or the Herdr mod, and says how it went.
    func install(_ target: InstallTarget) async {
        let binary = self.binary
        if target != .herdrMod, binary == nil {
            notice = "REDPEN_BINARY isn’t set, so there’s no Red Pen binary to install. Run the app with scripts/run."
            return
        }
        let home = home
        cliWorking = true
        defer { cliWorking = false }
        do {
            let said = try await Task.detached {
                switch target {
                case .command: try installCommand(binary: binary!, home: home)
                case .skill: try installSkill(binary: binary!, home: home)
                case .herdrMod: try installHerdrMod(home: home)
                }
            }.value
            lastSaid = said
            AppLog.shared.info(said)
        } catch {
            notice = said(error)
            lastSaid = notice
        }
        await loadCli()
    }

    // MARK: Hooks

    func loadHooks() async {
        guard let engine else { return }
        (hooksPath, hooksListed) = await engine.hooksSaid()
    }
}

extension Engine {
    @concurrent func readLink(_ url: String, outside: Bool) async throws -> RedPenLink {
        try core.readLink(url: url, outside: outside)
    }

    @concurrent func hotkeyText() async -> String {
        core.hotkey()
    }

    @concurrent func setHotkey(_ text: String) async throws {
        try core.setHotkey(hotkey: text)
    }

    @concurrent func setHooksOn(_ on: Bool) async {
        core.setHooksOn(on: on)
    }

    /// Where the hooks are listed, and how many there are or what's wrong with the file.
    @concurrent func hooksSaid() async -> (String, String) {
        let listed = switch Result(catching: { try core.hooksListed() }) {
        case .success(0): "None yet"
        case .success(1): "1 hook"
        case .success(let count): "\(count) hooks"
        case .failure(let error): said(error)
        }
        return (core.hooksPath(), listed)
    }
}

// MARK: The window

extension View {
    /// What the main window does for the app around it: captures how to open it again, starts what runs at launch, and
    /// tells of a crash or of a link or Open With that went wrong.
    func aroundTheWindow(_ model: AppModel) -> some View {
        modifier(AroundTheWindow(model: model, around: model.around))
    }
}

private struct AroundTheWindow: ViewModifier {
    let model: AppModel
    @Bindable var around: Around
    @Environment(\.openWindow) private var openWindow

    func body(content: Content) -> some View {
        content
            .task {
                around.openWindow = { openWindow(id: "main") }
                await around.launch(model)
            }
            .alert("Red Pen quit unexpectedly last time", isPresented: Binding(
                get: { around.crashReport != nil }, set: { if !$0 { around.crashReport = nil } }
            )) {
                Button("Show Report") { around.showCrashReport() }
                Button("OK", role: .cancel) { around.crashReport = nil }
            } message: {
                Text("A report of what happened is in your Logs folder.")
            }
            .alert("Red Pen", isPresented: Binding(
                get: { around.notice != nil && around.crashReport == nil }, set: { if !$0 { around.notice = nil } }
            )) {
                Button("OK", role: .cancel) { around.notice = nil }
            } message: {
                Text(around.notice ?? "")
            }
    }
}
