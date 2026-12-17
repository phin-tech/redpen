import AppKit
import Observation

/// What this app keeps about itself between runs, which the engine's settings file doesn't hold: whether Welcome has
/// been shown, the single keys, the text size and appearance, and the kept tabs. It's a file of its own beside the data
/// (`native-state.json`), never the GPUI app's `state.toml`, so a drive's throwaway copy keeps its own and Sam's is
/// never touched by one.
@MainActor @Observable
final class NativeState {
    static let shared = NativeState()

    /// The appearance chosen in Settings › General: the system's, or always light or dark.
    enum Appearance: String, Codable, CaseIterable {
        case system, light, dark

        var title: String {
            switch self {
            case .system: "Follow the System"
            case .light: "Light"
            case .dark: "Dark"
            }
        }
    }

    /// A pull request kept in a tab, with what it was showing.
    struct KeptTab: Codable, Equatable, Hashable {
        var key: String
        var title: String
        var showing: String
    }

    /// A named agent profile (agent + model + effort + optional lens/instructions), assignable to Explain, slash
    /// commands, or Specialist Reviews.
    struct AgentProfile: Codable, Equatable, Hashable, Identifiable {
        var id: String
        var name: String
        /// Raw name matching `AgentChoice` (`claude`, `pi`, `omp`, `pig`, `acp`).
        var agentRaw: String
        var model: String?
        var effort: String?
        /// Optional lens / instructions prepended when this profile runs.
        var instructions: String?
        /// Whether this profile also runs during "Review It with Specialists".
        var inSpecialistReview: Bool

        init(
            id: String, name: String, agentRaw: String,
            model: String? = nil, effort: String? = nil,
            instructions: String? = nil, inSpecialistReview: Bool = false
        ) {
            self.id = id
            self.name = name
            self.agentRaw = agentRaw
            self.model = model
            self.effort = effort
            self.instructions = instructions
            self.inSpecialistReview = inSpecialistReview
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            name = try c.decode(String.self, forKey: .name)
            agentRaw = try c.decode(String.self, forKey: .agentRaw)
            model = try c.decodeIfPresent(String.self, forKey: .model)
            effort = try c.decodeIfPresent(String.self, forKey: .effort)
            instructions = try c.decodeIfPresent(String.self, forKey: .instructions)
            inSpecialistReview = try c.decodeIfPresent(Bool.self, forKey: .inSpecialistReview) ?? false
        }

        var agentChoice: AgentChoice {
            AgentChoice.fromProfileRaw(agentRaw)
        }

        var override: AgentProfileOverride {
            AgentProfileOverride(agent: agentChoice, model: model, effort: effort)
        }

        /// Prepends this profile's instructions/lens to `prompt` when present.
        func apply(to prompt: String) -> String {
            guard let text = instructions?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
                return prompt
            }
            return "Instructions (\(name)):\n\(text)\n\n\(prompt)"
        }

        var summary: String {
            [agentChoice.profileLabel, model, effort]
                .compactMap { $0?.isEmpty == false ? $0 : nil }
                .joined(separator: " · ")
        }
    }

    struct Stored: Codable, Equatable {
        var welcomed = false
        var singleKeys = true
        /// How much bigger than the standard the text is: 1 is the standard.
        var textSize = 1.0
        var appearance = Appearance.system
        var tabs: [KeptTab] = []
        /// The kept tab shown last, shown again at launch.
        var activeTab: String?
        /// Local Changes clone folders kept in the sidebar between runs.
        var localFolders: [String] = []
        /// Named agent profiles (`Settings › Agent`).
        var agentProfiles: [AgentProfile] = []
        /// Whether initial starter profiles have been seeded once.
        var seededDefaultProfiles: Bool = false
        /// Task/command key (e.g. `"explain"`, `"ask.review"`) → `AgentProfile.id`.
        var profileAssignments: [String: String] = [:]

        init() {}

        // Each field is read if it's there, so a file from an earlier version still reads.
        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            welcomed = try container.decodeIfPresent(Bool.self, forKey: .welcomed) ?? false
            singleKeys = try container.decodeIfPresent(Bool.self, forKey: .singleKeys) ?? true
            textSize = try container.decodeIfPresent(Double.self, forKey: .textSize) ?? 1
            appearance = try container.decodeIfPresent(Appearance.self, forKey: .appearance) ?? .system
            tabs = try container.decodeIfPresent([KeptTab].self, forKey: .tabs) ?? []
            activeTab = try container.decodeIfPresent(String.self, forKey: .activeTab)
            localFolders = try container.decodeIfPresent([String].self, forKey: .localFolders) ?? []
            agentProfiles = try container.decodeIfPresent([AgentProfile].self, forKey: .agentProfiles) ?? []
            seededDefaultProfiles = try container.decodeIfPresent(Bool.self, forKey: .seededDefaultProfiles) ?? false
            profileAssignments = try container.decodeIfPresent([String: String].self, forKey: .profileAssignments) ?? [:]
        }
    }

    var stored: Stored {
        didSet { if stored != oldValue { save() } }
    }

    /// The file, in the folder the engine reads: the drive's copy, `.data/`, or Red Pen's own.
    let file: URL

    static let defaultProfiles: [AgentProfile] = [
        AgentProfile(
            id: "default-fast-explain",
            name: "Fast Explain",
            agentRaw: "claude",
            model: "haiku",
            effort: "low",
            instructions: "Give a concise, plain-English explanation of what this code does and why. Skip preamble.",
            inSpecialistReview: false
        ),
        AgentProfile(
            id: "default-deep-review",
            name: "Deep Review",
            agentRaw: "claude",
            model: "opus",
            effort: "high",
            instructions: "Focus on correctness, subtle edge cases, concurrency hazards, and architectural fit. Ignore minor style nits.",
            inSpecialistReview: false
        ),
        AgentProfile(
            id: "default-security",
            name: "Security Auditor",
            agentRaw: "claude",
            model: "sonnet",
            effort: "high",
            instructions: "Audit this diff for authentication/authorization flaws, injection risks, secret exposure, and trust-boundary issues.",
            inSpecialistReview: true
        ),
        AgentProfile(
            id: "default-tests",
            name: "Test & Edge-Case Checker",
            agentRaw: "claude",
            model: "sonnet",
            effort: "medium",
            instructions: "Identify missing tests, unhandled error paths, boundary conditions, and potential regressions.",
            inSpecialistReview: true
        ),
        AgentProfile(
            id: "default-omp-fast-explain",
            name: "Omp Fast Explain",
            agentRaw: "omp",
            model: nil,
            effort: "low",
            instructions: "Give a concise, plain-English explanation of what this code does and why. Skip preamble.",
            inSpecialistReview: false
        ),
        AgentProfile(
            id: "default-omp-deep-review",
            name: "Omp Deep Review",
            agentRaw: "omp",
            model: nil,
            effort: "high",
            instructions: "Focus on correctness, subtle edge cases, concurrency hazards, and architectural fit. Ignore minor style nits.",
            inSpecialistReview: false
        ),
        AgentProfile(
            id: "default-omp-security",
            name: "Omp Security Auditor",
            agentRaw: "omp",
            model: nil,
            effort: "high",
            instructions: "Audit this diff for authentication/authorization flaws, injection risks, secret exposure, and trust-boundary issues.",
            inSpecialistReview: true
        ),
        AgentProfile(
            id: "default-omp-tests",
            name: "Omp Test & Edge-Case Checker",
            agentRaw: "omp",
            model: nil,
            effort: "medium",
            instructions: "Identify missing tests, unhandled error paths, boundary conditions, and potential regressions.",
            inSpecialistReview: true
        ),
    ]

    private init() {
        file = Self.folder.appending(path: "native-state.json")
        let loaded = (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Stored.self, from: $0) } ?? Stored()
        stored = Driver.isDriving ? loaded : Self.seeded(loaded)
        if stored != loaded { save() }
    }

    /// `stored` with the starter profiles, if it's never had any of its own. Either way they aren't added again, so
    /// deleting every profile keeps them deleted.
    static func seeded(_ stored: Stored) -> Stored {
        guard !stored.seededDefaultProfiles else { return stored }
        var seeded = stored
        if seeded.agentProfiles.isEmpty { seeded.agentProfiles = defaultProfiles }
        seeded.seededDefaultProfiles = true
        return seeded
    }

    /// Reads the file again, as a launch does.
    func reread() {
        stored = (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Stored.self, from: $0) } ?? Stored()
    }

    /// The profile assigned to `taskKey` (e.g. `"explain"` or a slash command id), or nil for the main agent.
    func profile(for taskKey: String) -> AgentProfile? {
        guard let id = stored.profileAssignments[taskKey] else { return nil }
        return stored.agentProfiles.first { $0.id == id }
    }

    func assign(profileId: String?, to taskKey: String) {
        if let profileId, !profileId.isEmpty {
            stored.profileAssignments[taskKey] = profileId
        } else {
            stored.profileAssignments.removeValue(forKey: taskKey)
        }
    }

    func upsertProfile(_ profile: AgentProfile) {
        if let index = stored.agentProfiles.firstIndex(where: { $0.id == profile.id }) {
            stored.agentProfiles[index] = profile
        } else {
            stored.agentProfiles.append(profile)
        }
    }

    func removeProfile(id: String) {
        stored.agentProfiles.removeAll { $0.id == id }
        stored.profileAssignments = stored.profileAssignments.filter { $0.value != id }
    }

    /// Where the engine's data is, as `Engine.open` finds it; made-up pull requests keep theirs in a scratch folder.
    static var folder: URL {
        let environment = ProcessInfo.processInfo.environment
        if Examples.running { return Examples.folder }
        if let named = environment["REDPEN_DATA"] { return URL(filePath: named) }
        if Driver.isDriving { return FileManager.default.temporaryDirectory }
        return FileManager.default.homeDirectoryForCurrentUser.appending(path: ".config/redpen")
    }

    private func save() {
        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            try encoder.encode(stored).write(to: file, options: .atomic)
        } catch {
            AppLog.shared.info("native state not kept: \(error)")
        }
    }

    /// Puts the chosen appearance on the app. A driven run's appearance is the drive's, so it's left alone.
    func applyAppearance() {
        guard !Driver.isDriving else { return }
        NSApp.appearance = switch stored.appearance {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

extension AgentChoice {
    var profileRaw: String {
        switch self {
        case .claude: "claude"
        case .pi: "pi"
        case .omp: "omp"
        case .pig: "pig"
        case .acp: "acp"
        }
    }

    var profileLabel: String {
        switch self {
        case .claude: "Claude Code"
        case .pi: "Pi"
        case .omp: "OMP"
        case .pig: "Pig"
        case .acp: "ACP"
        }
    }

    static func fromProfileRaw(_ raw: String) -> AgentChoice {
        switch raw {
        case "pi": .pi
        case "omp": .omp
        case "pig": .pig
        case "acp": .acp
        default: .claude
        }
    }
}
