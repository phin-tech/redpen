import AppKit
import Carbon.HIToolbox
import SwiftUI

/// The driver's steps for the app around the window. Everything they write is in the run's copy of the data: its
/// settings, `hooks.toml`, a scratch clone, a home folder for the command line, its logs.
///
/// - `shell-open <url>`: a link as macOS hands it to the app. `shell-link <url>`: one clicked in the Agent panel.
///   `shell-link-lines <path>:<line>[@old]`: a link to lines of the selected pull request's diff, clicked there.
///   `shell-link-note <n>`: a link to the `n`th note on the changes shown, clicked there.
/// - `shell-expect-said <words>`: what the last link, Open With or install came to. `shell-expect-notice <words|none>`:
///   the alert over the window. `shell-dismiss`: closes it.
/// - `shell-hotkey-set <text>` (the settings file's form), `shell-expect-hotkey <as the Mac writes it>`,
///   `shell-hotkey-register` (registers ⌃⌥⇧⌘F19 for a moment, to see Carbon take one), `shell-hotkey-press`: as the
///   shortcut does.
/// - `shell-scratch-local`: makes a clone in the copy and opens its Local Changes. `shell-open-with-try`: makes the
///   copy's only Open With command a harmless echo into the copy. `shell-open-with <n>`: runs Pull Request › Open With's
///   `n`th. `shell-expect-opened <words>`: what the echo wrote.
/// - `shell-hooks-try`: Hooks on snooze, dismiss, mark and unmark echoing into the copy, turned on.
///   `shell-expect-hooked <words>`.
/// - `shell-announce <binary>`: says Red Pen is here, with that binary as its server, into a folder in the copy.
///   `shell-expect-announced <words>`: what it wrote.
/// - `shell-crash`: a crash report left in the run's logs, then looked for as a launch does. `shell-expect-crash
///   <yes|no>`.
/// - `shell-cli <binary>`: Red Pen's binary to install. `shell-install <command|skill>`: into the copy's home.
///   `shell-expect-cli <no|current|other> <no|current|other>`: the command's state and the skill's.
/// - `shell-expect-log <words>`: a line in the run's log file. `shell-expect-scheme`: the app's Info has
///   `redpen:`.
extension Driver.Probe {
    private var around: Around { model.around }
    private var data: URL { URL(filePath: ProcessInfo.processInfo.environment["REDPEN_DATA"] ?? NSTemporaryDirectory()) }

    func shellStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        switch word {
        case "shell-open":
            guard let url = URL(string: rest) else { return fail("no url \(rest)") }
            Around.open([url])
            try? await Task.sleep(for: .seconds(1))
        case "shell-link":
            guard let url = URL(string: rest) else { return fail("no url \(rest)") }
            await follow(url)
        case "shell-link-lines":
            guard let pull = model.pull else { return fail("no pull request selected") }
            let link = "redpen:diff/\(pull.repo)/\(pull.number)/\(rest)"
            guard let url = URL(string: link) else { return fail("no url \(link)") }
            await follow(url)
        case "shell-link-note":
            guard let at = Int(rest), let notes = model.changes?.notes, notes.indices.contains(at - 1) else {
                return fail("no note \(rest)")
            }
            guard let url = URL(string: "redpen:note/\(notes[at - 1].id)") else { return fail("no url") }
            await follow(url)
        case "shell-expect-said":
            let said = around.lastSaid ?? "nothing"
            check(said.contains(rest), "said “\(said)”, expected “\(rest)”")
        case "shell-expect-notice":
            let notice = around.notice ?? "none"
            check(rest == "none" ? notice == "none" : notice.contains(rest), "notice “\(notice)”, expected “\(rest)”")
        case "shell-dismiss":
            around.notice = nil
            around.crashReport = nil
            try? await Task.sleep(for: .seconds(0.5))
        case "shell-hotkey-set":
            await around.setHotkey(rest)
        case "shell-expect-hotkey":
            let said = around.hotkey?.said ?? "none"
            check(said == rest, "shortcut \(said), expected \(rest) (\(around.hotkeyProblem ?? "no problem"))")
        case "shell-hotkey-register":
            // A key no one uses, held only for this step, so a run never takes your shortcut.
            let hotkey = Hotkey(keyCode: UInt32(kVK_F19), control: true, option: true, shift: true, command: true,
                                said: "⌃⌥⇧⌘F19")
            let status = GlobalHotkey.shared.register(hotkey)
            check(status == noErr && GlobalHotkey.shared.isRegistered, "registered ⌃⌥⇧⌘F19: \(status)")
            GlobalHotkey.shared.unregister()
        case "shell-hotkey-press":
            GlobalHotkey.shared.onPress()
            try? await Task.sleep(for: .seconds(0.5))
        case "shell-scratch-local":
            let folder = data.appending(path: "clone")
            guard makeClone(folder) else { return fail("couldn't make a clone in the copy") }
            model.open(folder: folder.path)
            for _ in 0..<100 where model.changes?.folder != folder.path && model.error == nil {
                try? await Task.sleep(for: .milliseconds(50))
            }
            check(model.changes?.folder == folder.path, "Local Changes of the scratch clone: \(model.error ?? "shown")")
        case "shell-open-with-try":
            while !around.openWith.isEmpty { await around.removeOpenWith(at: 0) }
            let told = data.appending(path: "opened-with.txt").path
            await around.addOpenWith(OpenWithRow(
                name: Around.drivenCommand, label: Around.drivenCommand,
                command: "echo \"$REDPEN_NAME on $REDPEN_BRANCH\" > '\(told)'", login: false))
            check(around.openWith.count == 1, "\(around.openWith.count) Open With commands, expected 1")
        case "shell-open-with":
            guard let slot = Int(rest) else { return fail("shell-open-with wants a number") }
            AppCommands.run("open.with-\(slot)", model)
            for _ in 0..<160 where around.lastSaid?.hasPrefix("running") == true {
                try? await Task.sleep(for: .milliseconds(50))
            }
        case "shell-expect-opened":
            let text = await waitForFile("opened-with.txt", containing: rest)
            check(text.contains(rest), "opened with “\(text)”, expected “\(rest)”")
        case "shell-hooks-try":
            let hooked = data.appending(path: "hooked.txt").path
            let hooks = """
                [[hook]]
                on = "snoozed"
                run = "echo $REDPEN_EVENT $REDPEN_REPO#$REDPEN_NUMBER >> '\(hooked)'"

                [[hook]]
                on = "dismissed"
                run = "echo $REDPEN_EVENT $REDPEN_REPO#$REDPEN_NUMBER >> '\(hooked)'"

                [[hook]]
                on = "marked"
                run = "echo $REDPEN_EVENT $REDPEN_MARK >> '\(hooked)'"

                [[hook]]
                on = "unmarked"
                run = "echo $REDPEN_EVENT $REDPEN_MARK >> '\(hooked)'"

                """
            do {
                try hooks.write(to: data.appending(path: "hooks.toml"), atomically: true, encoding: .utf8)
            } catch {
                return fail("couldn't write the hooks: \(error)")
            }
            await model.engine?.setHooksOn(true)
            await around.loadHooks()
        case "shell-expect-hooked":
            let text = await waitForFile("hooked.txt", containing: rest)
            check(text.contains(rest), "hooks wrote “\(text)”, expected “\(rest)”")
        case "shell-crash":
            let report = AppLog.folder.appending(path: "crash-20261206-120000.log")
            try? "Version driven\n\nPanicked:\nthe engine broke\n".write(to: report, atomically: true, encoding: .utf8)
            let logs = AppLog.folder.path, diagnostics = AppLog.diagnostics.path
            let process = ProcessInfo.processInfo.processName
            around.crashReport = unseenCrashReport(logs: logs, diagnostics: diagnostics, process: process)
            try? await Task.sleep(for: .seconds(0.8))
        case "shell-expect-crash":
            let told = around.crashReport != nil ? "yes" : "no"
            check(told == rest, "crash told \(told), expected \(rest)")
        case "shell-cli":
            around.binaryOverride = rest
            await around.loadCli()
        case "shell-install":
            let target: Around.InstallTarget = switch rest {
            case "skill": .skill
            case "herdr": .herdrMod
            default: .command
            }
            await around.install(target)
        case "shell-expect-cli":
            func said(_ installed: Installed?) -> String {
                switch installed {
                case .no: "no"
                case .current: "current"
                case .other: "other"
                case nil: "none"
                }
            }
            let parts = rest.split(separator: " ")
            let got = parts.count >= 3
                ? "\(said(around.cli?.command)) \(said(around.cli?.skill)) \(said(around.cli?.herdrMod))"
                : "\(said(around.cli?.command)) \(said(around.cli?.skill))"
            check(got == rest, "command line \(got), expected \(rest)")
        case "shell-expect-log":
            AppLog.shared.flush()
            let log = (try? String(contentsOf: AppLog.shared.file, encoding: .utf8)) ?? ""
            check(log.contains(rest), "log has “\(rest)”: \(log.split(separator: "\n").suffix(3).joined(separator: " | "))")
        case "shell-announce":
            // Into a folder of the run's own, never the one the other apps read.
            let folder = data.appending(path: "apps")
            setenv("REDPEN_APPS", folder.path, 1)
            around.announce(as: rest)
        case "shell-expect-announced":
            let file = data.appending(path: "apps/redpen.json")
            let text = (try? String(contentsOf: file, encoding: .utf8)) ?? "nothing"
            check(text.contains(rest) && text.contains("\"mcp\""), "announced \(text), expected \(rest) mcp")
        case "shell-expect-scheme":
            let types = Bundle.main.infoDictionary?["CFBundleURLTypes"] as? [[String: Any]] ?? []
            let schemes = types.flatMap { $0["CFBundleURLSchemes"] as? [String] ?? [] }
            check(schemes.contains(linkScheme()), "schemes \(schemes), expected \(linkScheme())")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    /// Follows `url` as a click in the Agent panel does, and waits for it to land.
    private func follow(_ url: URL) async {
        around.lastSaid = nil
        _ = around.handle(url, in: model)
        for _ in 0..<300 where around.lastSaid == nil { try? await Task.sleep(for: .milliseconds(50)) }
        try? await Task.sleep(for: .seconds(0.5))
    }

    /// What the file `name` in the copy says, once it says `words` or a few seconds have gone.
    private func waitForFile(_ name: String, containing words: String) async -> String {
        let file = data.appending(path: name)
        for _ in 0..<160 {
            if let text = try? String(contentsOf: file, encoding: .utf8), text.contains(words) {
                return text.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            try? await Task.sleep(for: .milliseconds(50))
        }
        return ((try? String(contentsOf: file, encoding: .utf8)) ?? "nothing").trimmingCharacters(in: .newlines)
    }

    /// A clone of a made-up repository with a branch a commit past `main`, in the copy.
    private func makeClone(_ folder: URL) -> Bool {
        try? FileManager.default.removeItem(at: folder)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let steps: [[String]] = [
            ["init", "-q", "-b", "main"],
            ["remote", "add", "origin", "https://github.com/acme/api.git"],
            ["add", "."], ["commit", "-qm", "First"],
            ["checkout", "-qb", "paginate"],
        ]
        func git(_ args: [String]) -> Bool {
            let process = Process()
            process.executableURL = URL(filePath: "/usr/bin/git")
            process.arguments = args
            process.currentDirectoryURL = folder
            process.environment = ProcessInfo.processInfo.environment.merging([
                "GIT_AUTHOR_NAME": "Driven", "GIT_AUTHOR_EMAIL": "driven@example.com",
                "GIT_COMMITTER_NAME": "Driven", "GIT_COMMITTER_EMAIL": "driven@example.com",
            ]) { $1 }
            do { try process.run() } catch { return false }
            process.waitUntilExit()
            return process.terminationStatus == 0
        }
        do {
            try "fn main() {}\n".write(to: folder.appending(path: "main.rs"), atomically: true, encoding: .utf8)
        } catch { return false }
        for args in steps where !git(args) { return false }
        do {
            try "fn main() {\n    println!(\"paged\");\n}\n"
                .write(to: folder.appending(path: "main.rs"), atomically: true, encoding: .utf8)
        } catch { return false }
        return git(["commit", "-qam", "Paginate"])
    }
}
