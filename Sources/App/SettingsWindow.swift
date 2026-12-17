import AppKit
import ServiceManagement
import SwiftUI

/// The Settings window's panes, in the order its toolbar shows them.
enum SettingsPane: String, CaseIterable {
    case general, accounts, agent, profiles, triggers, apps, reviewing
}

/// What the Settings window shows and changes: the settings file's settings, the Accounts, and Open at Login, which
/// is the system's to keep rather than the settings file's.
@MainActor @Observable
final class Preferences {
    var settings: SettingsRecord?
    var agents: [AgentOption] = []
    var intervals: [UInt32] = [1, 3, 5, 10, 15]
    var accounts: [AccountRow] = []
    /// Whether `gh` is already signed in to GitHub on this Mac (checked offline, skipped in drives).
    var ghSignedIn = false
    var pane: SettingsPane = .general
    /// The Add Account sheet is open, from its button or the Red Pen menu.
    var addingAccount = false
    /// What went wrong last, shown under the pane's settings rather than in an alert.
    var error: String?
    var opensAtLogin = SMAppService.mainApp.status == .enabled
    var loginNeedsApproval = SMAppService.mainApp.status == .requiresApproval
    /// The interval changed; the window's refresh timer watches this to start again on the new one.
    var onIntervalChange: (UInt32) -> Void = { _ in }
    /// An Account was added, so the lists are worth fetching.
    var onAccountAdded: () -> Void = {}
    /// An Account was removed, so its pull requests leave the lists.
    var onAccountRemoved: () -> Void = {}

    private let engine: Engine?

    init(engine: Engine?) {
        self.engine = engine
    }

    func load() async {
        guard let engine else { return }
        do {
            let (settings, agents, intervals, accounts) = try await engine.preferences()
            self.settings = settings
            self.agents = agents
            self.intervals = intervals
            self.accounts = accounts
        } catch {
            self.error = "\(error)"
        }
    }

    /// Changes one setting and saves the file.
    func change(_ edit: (inout SettingsRecord) -> Void) {
        guard let engine, var settings else { return }
        let before = settings.refreshMinutes
        edit(&settings)
        guard settings != self.settings else { return }
        self.settings = settings
        if settings.refreshMinutes != before { onIntervalChange(settings.refreshMinutes) }
        Task {
            do { try await engine.save(settings) } catch { self.error = "\(error)" }
        }
    }

    func include(_ repo: String) async {
        guard let engine else { return }
        do {
            try await engine.include(repo)
            settings = try await engine.preferences().0
        } catch {
            self.error = "\(error)"
        }
    }

    func remove(_ account: AccountRow) async {
        guard let engine else { return }
        do {
            try await engine.removeAccount(account.id)
            accounts = try await engine.accounts()
            onAccountRemoved()
        } catch {
            self.error = "\(error)"
        }
    }

    /// Asks the Forge whose `token` it is and keeps it in the Keychain. Gives what went wrong, or nil.
    func add(forge: ForgeKind, host: String, token: String) async -> String? {
        // What can be said without the Forge is said first, in a scripted run too.
        if let engine {
            do { _ = try await engine.checkAccount(forge, host, token) } catch { return said(error) }
        }
        return await adding { try await $0.addAccount(forge, host, token) }
    }

    /// Adds the GitHub account `gh` is signed in to.
    func addThroughGh() async -> String? {
        await adding { try await $0.addGhAccount() }
    }

    /// Checks whether `gh` is already signed in locally, without reaching the network.
    func checkGh() async {
        guard let engine, !Driver.isDriving else { return }
        ghSignedIn = await engine.ghSignedIn()
    }

    /// Where the Forge makes a token: GitHub's pre-filled classic token page, or a Forgejo/Gitea host's applications
    /// page.
    static func tokenCreationURL(for forge: ForgeKind, host: String = "") -> URL? {
        let typed = host.trimmingCharacters(in: .whitespaces)
            .replacingOccurrences(of: "https://", with: "")
            .replacingOccurrences(of: "http://", with: "")
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        switch forge {
        case .gitHub:
            let domain = typed.isEmpty ? "github.com" : typed
            return URL(string: "https://\(domain)/settings/tokens/new?description=Red+Pen&scopes=repo,read:org")
        case .forgejo, .gitea:
            return typed.isEmpty ? nil : URL(string: "https://\(typed)/user/settings/applications")
        }
    }

    private func adding(_ add: (Engine) async throws -> AccountRow) async -> String? {
        // A scripted run never reaches a Forge or the Keychain.
        guard let engine, !Driver.isDriving else { return "Accounts can’t be added during a scripted run." }
        do {
            _ = try await add(engine)
            accounts = try await engine.accounts()
            onAccountAdded()
            return nil
        } catch {
            return said(error)
        }
    }

    /// Registers the app as a login item, or unregisters it. Only a signed app can be one, so a build run from the
    /// folder it was built in says why it can't.
    func setOpensAtLogin(_ on: Bool) {
        guard !Driver.isDriving else { return }
        do {
            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
            error = nil
        } catch {
            self.error = "Open at Login: \(error.localizedDescription)"
        }
        opensAtLogin = SMAppService.mainApp.status == .enabled
        loginNeedsApproval = SMAppService.mainApp.status == .requiresApproval
    }
}

extension Engine {
    @concurrent func preferences() async throws -> (SettingsRecord, [AgentOption], [UInt32], [AccountRow]) {
        (core.loadSettings(), core.agentOptions(), core.refreshIntervals(), try core.accounts())
    }

    @concurrent func save(_ settings: SettingsRecord) async throws {
        try core.saveSettings(record: settings)
    }

    @concurrent func include(_ repo: String) async throws {
        try core.includeRepository(repo: repo)
    }

    @concurrent func accounts() async throws -> [AccountRow] {
        try core.accounts()
    }

    @concurrent func removeAccount(_ id: Int64) async throws {
        try core.removeAccount(id: id)
    }

    @concurrent func addAccount(_ forge: ForgeKind, _ host: String, _ token: String) async throws -> AccountRow {
        try core.addAccount(forge: forge, host: host, token: token)
    }

    @concurrent func addGhAccount() async throws -> AccountRow {
        try core.addGhAccount()
    }

    @concurrent func ghSignedIn() async -> Bool {
        core.ghSignedIn()
    }
}

/// The Settings window (⌘,): a scrollable sidebar of grouped sections on the left, and a grouped form on the right.
struct SettingsWindow: View {
    @Bindable var preferences: Preferences
    let model: AppModel

    var body: some View {
        HStack(spacing: 0) {
            List(selection: $preferences.pane) {
                Section("App") {
                    Label("General", systemImage: "gearshape")
                        .tag(SettingsPane.general)
                    Label("Accounts", systemImage: "person.crop.circle")
                        .tag(SettingsPane.accounts)
                    Label("Reviewing", systemImage: "text.magnifyingglass")
                        .tag(SettingsPane.reviewing)
                }
                Section("Agents & Automation") {
                    Label("Agent", systemImage: "sparkles")
                        .tag(SettingsPane.agent)
                    Label("Profiles", systemImage: "slider.horizontal.3")
                        .tag(SettingsPane.profiles)
                    Label("Triggers", systemImage: "bolt")
                        .tag(SettingsPane.triggers)
                    Label("Apps", systemImage: "puzzlepiece.extension")
                        .tag(SettingsPane.apps)
                }
            }
            .listStyle(.sidebar)
            .frame(width: 190)

            Divider()

            Group {
                switch preferences.pane {
                case .general:
                    GeneralPane(preferences: preferences, model: model)
                case .accounts:
                    AccountsPane(preferences: preferences, model: model)
                case .agent:
                    AgentSettingsPane(preferences: preferences, setup: model.agent.setup)
                case .profiles:
                    ProfilesSettingsPane(preferences: preferences, setup: model.agent.setup, prompts: model.agent.prompts)
                case .triggers:
                    TriggersSettingsPane(model: model)
                case .apps:
                    AppsSettingsPane(setup: model.agent.setup)
                case .reviewing:
                    ReviewingPane(preferences: preferences, around: model.around, model: model)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(width: 740, height: 540)
        .task { await preferences.load() }
        .background(HiddenWhenDriving())
    }
}

/// What went wrong last, at the foot of a pane.
private struct ErrorFooter: View {
    @Bindable var preferences: Preferences

    var body: some View {
        if let error = preferences.error {
            Section {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.red)
                    .textSelection(.enabled)
                Button("Clear") { preferences.error = nil }
            }
        }
    }
}

struct GeneralPane: View {
    @Bindable var preferences: Preferences
    let model: AppModel

    var body: some View {
        Form {
            Section {
                Picker("Refresh every", selection: Binding(
                    get: { preferences.settings?.refreshMinutes ?? 3 },
                    set: { minutes in preferences.change { $0.refreshMinutes = minutes } }
                )) {
                    ForEach(preferences.intervals, id: \.self) { minutes in
                        Text(minutes == 1 ? "1 minute" : "\(minutes) minutes").tag(minutes)
                    }
                }
                LabeledContent("Last refreshed") {
                    Text(model.fetch.summary)
                        .foregroundStyle(.secondary)
                }
            } footer: {
                Text("Red Pen asks every Account again this often while it’s open. ⌘R refreshes now.")
                    .foregroundStyle(.secondary)
            }
            Section {
                Toggle("Open at login", isOn: Binding(
                    get: { preferences.opensAtLogin },
                    set: { preferences.setOpensAtLogin($0) }
                ))
                if preferences.loginNeedsApproval {
                    LabeledContent("Allow it in System Settings") {
                        Button("Open Login Items…") { SMAppService.openSystemSettingsLoginItems() }
                    }
                }
            }
            ShellSettingsSection()
            HotkeySection(around: model.around)
            CommandLineSection(around: model.around)
            Section("Updates") {
                Toggle("Check for updates automatically", isOn: Binding(
                    get: { UpdateChecker.shared.automaticChecks },
                    set: { UpdateChecker.shared.automaticChecks = $0 }
                ))
                LabeledContent("Current version") {
                    HStack(spacing: 8) {
                        Text(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.1.0")
                            .foregroundStyle(.secondary)
                        Button("Check Now…") { UpdateChecker.shared.checkForUpdates() }
                    }
                }
            }
            ErrorFooter(preferences: preferences)
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct AccountsPane: View {
    @Bindable var preferences: Preferences
    let model: AppModel
    @State private var removing: AccountRow?
    @State private var selected: Int64?

    var body: some View {
        Form {
            Section {
                if preferences.accounts.isEmpty {
                    Text("No Accounts yet. Add one to fetch its pull requests.")
                        .foregroundStyle(.secondary)
                }
                ForEach(preferences.accounts, id: \.id) { account in
                    HStack {
                        Image(systemName: "globe")
                            .foregroundStyle(.secondary)
                            .frame(width: 20)
                        VStack(alignment: .leading) {
                            Text(account.login)
                            Text(verbatim: "\(account.forgeName) · \(account.host)")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(account.throughGh ? "Through gh" : "Token in Keychain")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        Button("Remove…") { removing = account }
                    }
                    OrgsField(model: model, account: account)
                }
            } header: {
                Text("Accounts")
            } footer: {
                HStack {
                    Spacer()
                    Button("Add Account…") { preferences.addingAccount = true }
                        .keyboardShortcut("n")
                }
            }
            FollowingSection(model: model)
            ErrorFooter(preferences: preferences)
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
        .confirmationDialog(
            "Remove \(removing?.login ?? "") on \(removing?.host ?? "")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            presenting: removing
        ) { account in
            Button("Remove", role: .destructive) { Task { await preferences.remove(account) } }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Its pull requests stop being fetched. Its token stays in the Keychain.")
        }
        .sheet(isPresented: $preferences.addingAccount) { AddAccountSheet(preferences: preferences) }
    }
}

/// Adds an Account from a token pasted in, or `gh`'s. The token is checked with its Forge before it's kept.
struct AddAccountSheet: View {
    let preferences: Preferences
    @Environment(\.dismiss) private var dismiss
    @State private var forge: ForgeKind = .gitHub
    @State private var host = ""
    @State private var token = ""
    @State private var working = false
    @State private var problem: String?

    var body: some View {
        Form {
            Section {
                Picker("Forge", selection: $forge) {
                    Text("GitHub").tag(ForgeKind.gitHub)
                    Text("Forgejo").tag(ForgeKind.forgejo)
                    Text("Gitea").tag(ForgeKind.gitea)
                }
                TextField("Host", text: $host, prompt: Text(forge == .gitHub ? "github.com" : "git.example.com"))
                SecureField("Token", text: $token, prompt: Text("Paste a personal access token"))
            } header: {
                Text("Add an Account")
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text("The token is checked with the Forge, then kept in your Keychain. For GitHub, select the "
                        + "repo and read:org scopes.")
                        .foregroundStyle(.secondary)
                    if let page = tokenPage {
                        Link("Create a token on \(page.host() ?? "the Forge")…", destination: page)
                    }
                }
            }
            if forge == .gitHub && preferences.ghSignedIn && !preferences.accounts.contains(where: \.throughGh) {
                Section {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("GitHub CLI is signed in")
                            Text("Connect without creating a token.").font(.callout).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Use gh’s Account") { run { await preferences.addThroughGh() } }
                            .disabled(working)
                    }
                }
            }
            if let problem {
                Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }
        }
        .formStyle(.grouped)
        .frame(width: 420)
        .background(HiddenWhenDriving())
        .fixedSize(horizontal: false, vertical: true)
        .task { await preferences.checkGh() }
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { dismiss() }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Add") { run { await preferences.add(forge: forge, host: host, token: token) } }
                    .disabled(working || token.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
    }

    /// Where the Forge makes a token: GitHub's settings, or a Forgejo or Gitea host's applications page.
    private var tokenPage: URL? {
        Preferences.tokenCreationURL(for: forge, host: host)
    }

    private func run(_ add: @escaping () async -> String?) {
        working = true
        problem = nil
        Task {
            problem = await add()
            working = false
            if problem == nil { dismiss() }
        }
    }
}

struct ReviewingPane: View {
    @Bindable var preferences: Preferences
    let around: Around
    let model: AppModel
    @State private var clones = ""

    var body: some View {
        Form {
            Section {
                TextField("Clone folders", text: $clones,
                          prompt: Text(preferences.settings?.usualClones.joined(separator: ", ") ?? ""))
                    .onSubmit(saveClones)
            } header: {
                Text("Clones")
            } footer: {
                Text("Folders your clones are in, with commas between. A pull request’s whole files are read from a "
                    + "clone that has its head commit.")
                    .foregroundStyle(.secondary)
            }
            Section("Excluded Repositories") {
                let excluded = preferences.settings?.excluded ?? []
                if excluded.isEmpty {
                    Text("None. Exclude a repository from a pull request’s menu in Red Pen.")
                        .foregroundStyle(.secondary)
                }
                ForEach(excluded, id: \.repo) { repo in
                    HStack {
                        Text(repo.repo)
                        Spacer()
                        Text(until(repo)).foregroundStyle(.secondary)
                        Button("Include Again") { Task { await preferences.include(repo.repo) } }
                    }
                }
            }
            if let limited = preferences.settings?.limitedTo, !limited.isEmpty {
                Section("Only These Repositories") {
                    ForEach(limited, id: \.self) { Text($0) }
                }
            }
            NoteStyleSection(model: model)
            OpenWithSection(around: around)
            HooksSection(around: around)
            ErrorFooter(preferences: preferences)
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
        .onAppear { clones = preferences.settings?.clones.joined(separator: ", ") ?? "" }
        .onChange(of: preferences.settings?.clones) { _, kept in
            clones = kept?.joined(separator: ", ") ?? ""
        }
        .onDisappear(perform: saveClones)
    }

    private func saveClones() {
        let folders = clones.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        preferences.change { $0.clones = folders }
    }

    private func until(_ repo: ExcludedRepo) -> String {
        guard let until = repo.until else { return "For good" }
        let date = Date(timeIntervalSince1970: TimeInterval(until))
        return "Until \(date.formatted(date: .abbreviated, time: .shortened))"
    }
}

/// Keeps a window a scripted run opens off every screen, as the driver keeps the main one. SwiftUI centres the
/// Settings window as it shows it and moves it as panes change its height, so it's put back off screen each time, and
/// it's see-through until then so it never shows where it was put. A capture draws it whatever its alpha.
struct HiddenWhenDriving: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView { Probe() }
    func updateNSView(_ view: NSView, context: Context) {}

    final class Probe: NSView {
        private var watching: [NSObjectProtocol] = []

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard Driver.isDriving, let window, watching.isEmpty else { return }
            window.alphaValue = 0
            window.ignoresMouseEvents = true
            Self.hide(window)
            watching = [NSWindow.didMoveNotification, NSWindow.didResizeNotification].map { name in
                NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { note in
                    guard let window = note.object as? NSWindow else { return }
                    MainActor.assumeIsolated { Self.hide(window) }
                }
            }
        }

        private static func hide(_ window: NSWindow) {
            if window.frame.origin.x > -10_000 { window.setFrameOrigin(NSPoint(x: -20_000, y: -20_000)) }
        }
    }
}
