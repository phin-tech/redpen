import AppKit
import Observation
import SwiftUI
import UniformTypeIdentifiers

/// Live review state shared by Local Changes (live sync + `Agent listening` heartbeat + disk-change detection) and
/// Plan Review (Markdown plan sessions, inline annotations, multiple-choice agent questions, and review rounds).
@MainActor @Observable
final class LiveState {
    // MARK: Local Changes live sync

    /// Active agent listening for a round on the currently open Local Changes branch.
    var localListener: LiveListener?
    /// True when the branch's commits or working tree changed on disk since it was last read.
    var localUpdatedOnDisk = false
    @ObservationIgnored var lastNotesStamp: Int64 = 0
    @ObservationIgnored var localTickCount = 0

    // MARK: Plan Review

    var plans: [PlanSummary] = []
    var activePlan: PlanView?
    var problem: String?
    @ObservationIgnored var lastPlansStamp: Int64 = 0

    // Round composer sheet for the active plan
    var composingRound = false
    var roundSummary = ""
    var roundVerdict = ReviewVerdict.approve
    var roundSending = false
    var roundSaid: String?
    var roundSent = false
}

extension AppModel {
    /// Whether a Plan Review is currently shown.
    var showsPlan: Bool {
        if case .plan(let id) = destination { return live.activePlan?.id == id }
        return false
    }

    /// Loads the Plans list for the sidebar.
    func reloadPlans() async {
        guard let engine else { return }
        live.plans = await engine.listPlans()
        live.lastPlansStamp = await engine.plansStamp()
        if case .plan(let id) = destination {
            live.activePlan = await engine.loadPlan(id)
        }
    }

    /// Opens a Plan Review by id, refreshing the sidebar list if needed.
    func openPlan(id: String) async {
        guard let engine else { return }
        live.plans = await engine.listPlans()
        live.activePlan = await engine.loadPlan(id)
        destination = .plan(id)
    }

    /// Opens a Markdown file from disk as a Plan Review.
    func choosePlanFile() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [.plainText, UTType(filenameExtension: "md") ?? .plainText]
        panel.prompt = "Review Plan"
        panel.message = "Choose a Markdown plan or spec to review."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task { await openPlanFile(url.path) }
    }

    func openPlanFile(_ path: String) async {
        guard let engine else { return }
        do {
            let plan = try await engine.openPlanFile(path)
            live.activePlan = plan
            live.plans = await engine.listPlans()
            destination = .plan(plan.id)
        } catch {
            live.problem = said(error)
        }
    }

    func reloadActivePlanFromDisk() async {
        guard let engine, let id = live.activePlan?.id else { return }
        do {
            live.activePlan = try await engine.reloadPlanFromDisk(id)
            live.plans = await engine.listPlans()
        } catch {
            live.problem = said(error)
        }
    }

    func deletePlan(_ id: String) async {
        guard let engine else { return }
        do {
            try await engine.deletePlan(id)
            if case .plan(let current) = destination, current == id {
                destination = .place(.everything)
                live.activePlan = nil
            }
            live.plans = await engine.listPlans()
        } catch {
            live.problem = said(error)
        }
    }

    func addPlanNote(
        quote: String?, line: UInt32?, ink: NoteInk, body: String, replyTo: Int64? = nil, suggestion: String? = nil
    ) async {
        guard let engine, let planId = live.activePlan?.id else { return }
        do {
            _ = try await engine.addPlanNote(
                planId, quote: quote, line: line, ink: ink, body: body, replyTo: replyTo, suggestion: suggestion)
            await reloadPlans()
        } catch {
            live.problem = said(error)
        }
    }

    func answerPlanOptions(noteId: Int64, selected: [String]) async {
        guard let engine, let planId = live.activePlan?.id else { return }
        do {
            try await engine.answerPlanOptions(planId, noteId: noteId, selected: selected)
            await reloadPlans()
        } catch {
            live.problem = said(error)
        }
    }

    func togglePlanNoteResolved(_ note: PlanNote) async {
        guard let engine, let planId = live.activePlan?.id else { return }
        do {
            try await engine.resolvePlanNote(planId, noteId: note.id, resolved: !note.resolved)
            await reloadPlans()
        } catch {
            live.problem = said(error)
        }
    }

    func deletePlanNote(_ noteId: Int64) async {
        guard let engine, let planId = live.activePlan?.id else { return }
        do {
            try await engine.deletePlanNote(planId, noteId: noteId)
            await reloadPlans()
        } catch {
            live.problem = said(error)
        }
    }

    func openPlanRound(verdict: ReviewVerdict? = nil) {
        guard showsPlan else { return }
        if live.roundSent {
            live.roundSummary = ""
            live.roundVerdict = verdict ?? .approve
        } else if let verdict {
            live.roundVerdict = verdict
        }
        live.roundSaid = nil
        live.roundSent = false
        live.composingRound = true
    }

    func planRoundDraft(summary: String, verdict: ReviewVerdict) async -> Result<PlanRoundDraft, Error>? {
        guard let engine, let planId = live.activePlan?.id else { return nil }
        do {
            return .success(try await engine.planRoundDraft(planId, summary: summary, verdict: verdict))
        } catch {
            return .failure(error)
        }
    }

    func sendPlanRound(summary: String, verdict: ReviewVerdict) async {
        guard let engine, let planId = live.activePlan?.id, !live.roundSending else { return }
        live.roundSending = true
        defer { live.roundSending = false }
        do {
            let id = try await engine.sendPlanRound(planId, summary: summary, verdict: verdict)
            live.roundSent = true
            live.roundSaid = "Sent round #\(id). A listening agent receives it immediately."
            log("sent plan round \(id) on \(planId)")
            await reloadPlans()
        } catch {
            live.roundSaid = said(error)
        }
    }

    func copyPlanRound(summary: String, verdict: ReviewVerdict) async {
        switch await planRoundDraft(summary: summary, verdict: verdict) {
        case .success(let draft):
            DiffPasteboard.put(draft.text)
            live.roundSaid = "Copied as a prompt. It’s not sent, so notes stay open."
        case .failure(let error):
            live.roundSaid = said(error)
        case nil:
            break
        }
    }

    // MARK: Live polling loops

    /// Checks whether the open Local Changes have new notes/tours in SQLite, an active listening agent, or disk edits.
    func syncLocalOnce() async {
        guard let engine, let subject = changes?.subject, let folder = subject.folder else {
            live.localListener = nil
            live.localUpdatedOnDisk = false
            return
        }
        live.localListener = await engine.liveListener(subject.key)
        if let stamp = try? await engine.notesChanged(), stamp != live.lastNotesStamp {
            let hadStamp = live.lastNotesStamp != 0
            live.lastNotesStamp = stamp
            if hadStamp {
                await reloadMarks()
                if let tour = try? await engine.tour(subject), var current = changes, current.subject.key == subject.key {
                    let gainedTour = current.tour == nil && tour != nil
                    current.tour = tour
                    loads += 1
                    current.version = loads
                    changes = current
                    if gainedTour { showsTour = true }
                }
            }
        }
        // Check git diff on disk periodically (skip in drives so scripted runs stay deterministic).
        guard !Driver.isDriving else { return }
        live.localTickCount += 1
        if live.localTickCount % 4 == 0, !live.localUpdatedOnDisk {
            if let fresh = try? await engine.localChangesMeta(folder),
               fresh.head != subject.head || fresh.patch != subject.patch {
                live.localUpdatedOnDisk = true
            }
        }
    }

    /// Checks whether any plan file or listener heartbeat changed on disk and refreshes Plans state live.
    func syncPlansOnce() async {
        guard let engine else { return }
        let stamp = await engine.plansStamp()
        if stamp != live.lastPlansStamp {
            live.lastPlansStamp = stamp
            live.plans = await engine.listPlans()
            if case .plan(let id) = destination {
                live.activePlan = await engine.loadPlan(id)
            }
        }
    }

    /// Removes a Local Changes folder from the sidebar and persisted state.
    func removeFolder(_ folder: String) {
        folders.removeAll { $0 == folder }
        if !Driver.isDriving {
            NativeState.shared.stored.localFolders = folders
        }
        if case .local(let current) = destination, current == folder {
            destination = .place(.everything)
            changes = nil
        }
    }
}

extension Engine {
    @concurrent func notesChanged() async throws -> Int64 {
        try core.notesChanged()
    }

    @concurrent func liveListener(_ subject: String) async -> LiveListener? {
        core.liveListener(subject: subject)
    }

    @concurrent func localChangesMeta(_ folder: String) async throws -> LocalChanges {
        try core.localChanges(folder: folder)
    }

    @concurrent func listPlans() async -> [PlanSummary] {
        core.listPlans()
    }

    @concurrent func plansStamp() async -> Int64 {
        core.plansStamp()
    }

    @concurrent func loadPlan(_ id: String) async -> PlanView? {
        core.loadPlan(id: id)
    }

    @concurrent func openPlanFile(_ path: String) async throws -> PlanView {
        try core.openPlanFile(path: path)
    }

    @concurrent func savePlan(id: String?, title: String, markdown: String, filePath: String? = nil, folder: String? = nil) async throws -> PlanView {
        try core.savePlan(id: id, title: title, markdown: markdown, filePath: filePath, folder: folder)
    }

    @concurrent func reloadPlanFromDisk(_ id: String) async throws -> PlanView {
        try core.reloadPlanFromDisk(id: id)
    }

    @concurrent func deletePlan(_ id: String) async throws {
        try core.deletePlan(id: id)
    }

    @concurrent func addPlanNote(
        _ planId: String, quote: String?, line: UInt32?, ink: NoteInk, body: String, replyTo: Int64?, suggestion: String?
    ) async throws -> Int64 {
        try core.addPlanNote(
            planId: planId, quote: quote, line: line, ink: ink, body: body, replyTo: replyTo, suggestion: suggestion)
    }

    @concurrent func answerPlanOptions(_ planId: String, noteId: Int64, selected: [String]) async throws {
        try core.answerPlanOptions(planId: planId, noteId: noteId, selectedOptions: selected)
    }

    @concurrent func resolvePlanNote(_ planId: String, noteId: Int64, resolved: Bool) async throws {
        try core.resolvePlanNote(planId: planId, noteId: noteId, resolved: resolved)
    }

    @concurrent func deletePlanNote(_ planId: String, noteId: Int64) async throws {
        try core.deletePlanNote(planId: planId, noteId: noteId)
    }

    @concurrent func planRoundDraft(_ planId: String, summary: String, verdict: ReviewVerdict) async throws -> PlanRoundDraft {
        try core.planRoundDraft(planId: planId, summary: summary, verdict: verdict)
    }

    @concurrent func sendPlanRound(_ planId: String, summary: String, verdict: ReviewVerdict) async throws -> Int64 {
        try core.sendPlanRound(planId: planId, summary: summary, verdict: verdict)
    }
}
