import AppKit
import SwiftUI

// The Settings of the app around the window: the shortcut from any app and the command line in General, Open With and
// Hooks in Reviewing. Each pane adds its section with one line.

extension AppCommands {
    /// The app menu's: installing the command line, as Settings › General does.
    static let aroundApp: [AppCommand] = [
        AppCommand(id: "app.install-command", name: "Install the redpen Command", place: MenuPlace(spot: .app, section: 1),
                   keywords: ["cli", "terminal", "path", "link"]) { context in
            Task { await context.model.around.install(.command) }
        },
        AppCommand(id: "app.install-skill", name: "Install the Agent Skill", place: MenuPlace(spot: .app, section: 1),
                   keywords: ["claude", "skill", "agent", "cli"]) { context in
            Task { await context.model.around.install(.skill) }
        },
        AppCommand(id: "app.install-herdr-mod", name: "Install the Herdr Mod", place: MenuPlace(spot: .app, section: 1),
                   keywords: ["herdr", "mod", "extension", "sidebar"]) { context in
            Task { await context.model.around.install(.herdrMod) }
        },
    ]
}

/// General's shortcut from any app: what it is, a way to type a new one, and why it didn't register.
struct HotkeySection: View {
    @Bindable var around: Around
    @State private var monitor: Any?

    var body: some View {
        Section {
            LabeledContent("Bring Red Pen forward") {
                HStack {
                    Text(around.recordingHotkey ? "Type a shortcut…" : around.hotkey?.said ?? around.hotkeyText)
                        .font(.body.monospaced())
                        .foregroundStyle(around.recordingHotkey ? .secondary : .primary)
                    Button(around.recordingHotkey ? "Cancel" : "Change…") { around.recordingHotkey ? stop() : record() }
                    Button("Default") { Task { await around.setHotkey("ctrl+alt+super+Space") } }
                        .disabled(around.hotkeyText == "ctrl+alt+super+Space")
                }
            }
            if let problem = around.hotkeyProblem {
                Label(problem, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
        } footer: {
            Text("A shortcut that works in any app. Red Pen reads the same setting, so with both open, change one.")
                .foregroundStyle(.secondary)
        }
        .onDisappear(perform: stop)
    }

    /// Listens for the next key: one with ⌃, ⌥ or ⌘ becomes the shortcut, Escape stops listening.
    private func record() {
        around.recordingHotkey = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            if event.keyCode == 53 {
                stop()
                return nil
            }
            let flags = event.modifierFlags
            guard let text = hotkeyFrom(
                keyCode: UInt32(event.keyCode), control: flags.contains(.control), option: flags.contains(.option),
                shift: flags.contains(.shift), command: flags.contains(.command))
            else {
                NSSound.beep()
                return nil
            }
            stop()
            Task { await around.setHotkey(text) }
            return nil
        }
    }

    private func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        around.recordingHotkey = false
    }
}

/// General's command line: the `redpen` command, agent skills, and MCP server config.
struct CommandLineSection: View {
    @Bindable var around: Around
    @State private var copiedMcp: String?

    var body: some View {
        Section {
            if let cli = around.cli {
                row("redpen command", cli.command, at: cli.commandAt, target: .command)
                row("Agent skill", combinedSkill(cli), at: "\(cli.skillAt) & \(cli.agentsSkillAt)", target: .skill)
                row("Herdr mod", cli.herdrMod, at: cli.herdrModAt, target: .herdrMod)
                LabeledContent {
                    HStack(spacing: 8) {
                        Button(copiedMcp == "cli" ? "Copied" : "Copy claude mcp add") {
                            copyMcp(cli.mcpCommand, tag: "cli")
                        }
                        Button(copiedMcp == "json" ? "Copied" : "Copy JSON") {
                            copyMcp(cli.mcpJson, tag: "json")
                        }
                    }
                } label: {
                    Text("MCP server")
                    Text(verbatim: cli.mcpCommand)
                        .font(.callout.monospaced())
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            } else {
                Label("The bundled redpen helper wasn’t found in this build. Rebuild with scripts/build.",
                      systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.secondary)
            }
        } header: {
            Text("Command Line & MCP")
        } footer: {
            Text("The bundled redpen binary runs both the CLI (`redpen poll`, `redpen open`, `redpen plan`, `redpen doctor`) "
                + "and the live MCP server (`redpen mcp`) for Local Changes and Plan Review.")
                .foregroundStyle(.secondary)
        }
        .task { await around.loadCli() }
    }

    private func combinedSkill(_ cli: CliState) -> Installed {
        if cli.skill == .current && cli.agentsSkill == .current { return .current }
        if cli.skill == .no && cli.agentsSkill == .no { return .no }
        return .other(what: "partially installed or from another version")
    }

    private func copyMcp(_ text: String, tag: String) {
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(text, forType: .string)
        copiedMcp = tag
    }

    private func row(_ title: String, _ installed: Installed, at: String, target: Around.InstallTarget) -> some View {
        LabeledContent {
            Button(installed == .current ? "Install Again" : "Install") {
                Task { await around.install(target) }
            }
            .disabled(around.cliWorking)
        } label: {
            Text(title)
            Text(verbatim: "\(at) · \(said(installed))")
        }
    }

    private func said(_ installed: Installed) -> String {
        switch installed {
        case .no: "not installed"
        case .current: "installed"
        case .other(let what): "installed, \(what)"
        }
    }
}

/// Reviewing's Open With: your commands, with Remove, and examples to add.
struct OpenWithSection: View {
    @Bindable var around: Around

    var body: some View {
        Section {
            if around.openWith.isEmpty {
                Text("None yet. Add one to open a pull request’s folder in another app.")
                    .foregroundStyle(.secondary)
            }
            ForEach(Array(around.openWith.enumerated()), id: \.offset) { index, command in
                LabeledContent {
                    Button("Remove") { Task { await around.removeOpenWith(at: index) } }
                } label: {
                    Text(verbatim: index < 9 ? "\(command.label)  ⌃⇧\(index + 1)" : command.label)
                    Text(verbatim: command.login ? "\(command.command)  (login shell)" : command.command)
                        .font(.callout.monospaced())
                        .lineLimit(2)
                }
            }
        } header: {
            HStack {
                Text("Open With")
                Spacer()
                Menu("Add") {
                    ForEach(openWithExamples(), id: \.name) { example in
                        Button(example.name) { Task { await around.addOpenWith(example) } }
                    }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
            }
        } footer: {
            Text("Each runs in the pull request’s folder (a clone with its head commit, else a copy of the repository) "
                + "or Local Changes’ clone, told about it in REDPEN_FOLDER, REDPEN_NUMBER, REDPEN_URL and the rest. "
                + "Change them as [[open_with]] in the settings file.")
                .foregroundStyle(.secondary)
        }
        .task { await around.loadOpenWith() }
    }
}

/// Reviewing's Hooks: where they're listed and how many, as `docs/hooks.md` in Red Pen describes them.
struct HooksSection: View {
    @Bindable var around: Around

    var body: some View {
        Section {
            LabeledContent {
                Button("Show in Finder") {
                    guard !Driver.isDriving else { return }
                    let file = URL(filePath: around.hooksPath)
                    if FileManager.default.fileExists(atPath: file.path) {
                        NSWorkspace.shared.activateFileViewerSelecting([file])
                    } else {
                        NSWorkspace.shared.open(file.deletingLastPathComponent())
                    }
                }
            } label: {
                Text(around.hooksListed)
                Text(verbatim: (around.hooksPath as NSString).abbreviatingWithTildeInPath)
                    .font(.callout.monospaced())
            }
        } header: {
            Text("Hooks")
        } footer: {
            Text("Programs of yours run when a pull request is reviewed, asked of you, returned to, snoozed or "
                + "dismissed, each given it as JSON. How each went is in the log.")
                .foregroundStyle(.secondary)
        }
        .task { await around.loadHooks() }
    }
}
