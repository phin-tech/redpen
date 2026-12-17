import AppKit

/// Driver steps for live MCP review and Plan Review (`PlanReview.swift`, `Contents/Helpers/redpen`).
///
/// - `live-expect-bundled`: checks that `Contents/Helpers/redpen` is bundled and executable.
/// - `live-mcp <tool> <json-args>`: invokes a tool on the bundled `Contents/Helpers/redpen mcp` over stdio against
///   the drive's `REDPEN_DATA` copy, keeping its text response.
/// - `live-expect-mcp <words>`: asserts the last `live-mcp` call returned text containing `<words>`.
/// - `live-plan-open <id>`: opens `redpen-native:plan/<id>` through the URL handler.
/// - `live-plan-note <wrong|consider|note> <body…>`: adds a user note on line 3 of the active plan.
/// - `live-plan-answer <noteId> <option>`: selects `<option>` on an agent multiple-choice question.
/// - `live-plan-round <approve|changes|comment> [summary…]`: opens the Plan Round sheet, writes verdict/summary.
/// - `live-plan-send`: sends the plan round; `live-plan-close`: closes the sheet.
/// - `live-expect-plan <id> <status>`: checks the active plan's id and status (`reviewing|approved|needsChanges|commented`).
extension Driver.Probe {
    func liveStep(_ word: String, _ rest: String, in window: NSWindow) async -> Bool {
        switch word {
        case "live-expect-bundled":
            let helper = Bundle.main.bundleURL.appending(path: "Contents/Helpers/redpen").path(percentEncoded: false)
            check(FileManager.default.isExecutableFile(atPath: helper), "bundled helper missing at \(helper)")
        case "live-mcp":
            let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
            guard let tool = parts.first, !tool.isEmpty else {
                return fail("live-mcp <tool> [json-args]")
            }
            let argsJson = parts.count > 1 ? parts[1] : "{}"
            guard let data = ProcessInfo.processInfo.environment["REDPEN_DATA"] else {
                return fail("no REDPEN_DATA")
            }
            let helper = Bundle.main.bundleURL.appending(path: "Contents/Helpers/redpen").path(percentEncoded: false)
            guard FileManager.default.isExecutableFile(atPath: helper) else {
                return fail("no bundled redpen at \(helper)")
            }
            let request = #"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"\#(tool)","arguments":\#(argsJson)}}"# + "\n"
            let output = await runBundledMcp(helper: helper, data: data, input: request)
            lastMcpOutput = output
            say("mcp \(tool): \(output.prefix(180))")
            await model.syncPlansOnce()
            await model.syncLocalOnce()
        case "live-expect-mcp":
            check(lastMcpOutput.contains(rest), "mcp output “\(lastMcpOutput)”, expected “\(rest)”")
        case "live-plan-open":
            if let url = URL(string: "redpen-native:plan/\(rest)") {
                await model.around.follow(url, outside: true, in: model)
                try? await Task.sleep(for: .milliseconds(400))
            }
        case "live-plan-note":
            let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
            let inks: [String: NoteInk] = ["wrong": .wrong, "consider": .consider, "note": .note, "house": .house]
            guard parts.count == 2, let ink = inks[parts[0]] else {
                return fail("live-plan-note <wrong|consider|note> <body>")
            }
            await model.addPlanNote(quote: nil, line: 3, ink: ink, body: parts[1])
            try? await Task.sleep(for: .milliseconds(300))
        case "live-plan-answer":
            let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
            guard parts.count == 2, let id = Int64(parts[0]) else {
                return fail("live-plan-answer <noteId> <option>")
            }
            await model.answerPlanOptions(noteId: id, selected: [parts[1]])
            try? await Task.sleep(for: .milliseconds(300))
        case "live-plan-round":
            let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
            let verdicts: [String: ReviewVerdict] = ["approve": .approve, "changes": .requestChanges, "comment": .comment]
            guard let first = parts.first, let verdict = verdicts[first] else {
                return fail("live-plan-round <approve|changes|comment> [summary]")
            }
            model.openPlanRound(verdict: verdict)
            model.live.roundSummary = parts.count > 1 ? parts[1] : ""
            try? await Task.sleep(for: .milliseconds(400))
        case "live-plan-send":
            await model.sendPlanRound(summary: model.live.roundSummary, verdict: model.live.roundVerdict)
            try? await Task.sleep(for: .milliseconds(400))
        case "live-plan-close":
            model.live.composingRound = false
            try? await Task.sleep(for: .milliseconds(400))
        case "live-expect-plan":
            let parts = rest.split(separator: " ").map(String.init)
            guard parts.count == 2 else { return fail("live-expect-plan <id> <status>") }
            let gotId = model.live.activePlan?.id ?? "none"
            let gotStatus = model.live.activePlan.map { "\($0.status)" } ?? "none"
            check(gotId == parts[0] && gotStatus == parts[1], "plan is \(gotId)/\(gotStatus), expected \(parts[0])/\(parts[1])")
        default:
            return fail("no step \(word)")
        }
        return true
    }

    private func runBundledMcp(helper: String, data: String, input: String) async -> String {
        await Task.detached {
            let process = Process()
            process.executableURL = URL(filePath: helper)
            process.arguments = ["mcp"]
            var env = ProcessInfo.processInfo.environment
            env["REDPEN_DATA"] = data
            env["REDPEN_SETTINGS"] = "\(data)/settings.toml"
            env["REDPEN_NO_OPEN"] = "1"
            process.environment = env
            let stdinPipe = Pipe()
            let stdoutPipe = Pipe()
            process.standardInput = stdinPipe
            process.standardOutput = stdoutPipe
            process.standardError = stdoutPipe
            do {
                try process.run()
            } catch {
                return "error: \(error)"
            }
            stdinPipe.fileHandleForWriting.write(Data(input.utf8))
            try? stdinPipe.fileHandleForWriting.close()
            let bytes = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return String(decoding: bytes, as: UTF8.self)
        }.value
    }
}

@MainActor private var lastMcpOutput = ""
