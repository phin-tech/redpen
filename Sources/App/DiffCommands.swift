import AppKit
import os
import SwiftUI

/// Where a move through the diff goes.
enum DiffMove {
    case nextChange, previousChange, nextFile, previousFile
}

/// How the diff is shown, and the moves asked of it from the menus. The menus act on this through the model, as the Go
/// menu does, so they work in a driven run too.
@MainActor @Observable
final class DiffState {
    /// Counts the moves asked for, so asking for the same one again moves again.
    var moves = 0
    var move = DiffMove.nextChange

    var hidesWhitespace = DiffOptions.hidesWhitespace {
        didSet { DiffOptions.hidesWhitespace = hidesWhitespace }
    }

    /// Side by side: removed lines on the left, added on the right. Kept for next time, as the GPUI app keeps it.
    var split = DiffOptions.split {
        didSet { DiffOptions.split = split }
    }
    /// Every line of the whole files, rather than only those around the changes.
    var wholeFiles = false
    /// The kinds hidden from the diff (`DiffLook.swift`), for the open changes only.
    var hidden: Set<DiffLayer> = []
    /// The tour's stop pinned under its lines.
    var pinned: PinnedStop?
    private var shownKey: String?
    /// The head each pull request's changes were last looked at before this run first showed them at a head, by
    /// `key@head`: asked once, since the changes may be shown again before the first asking is done.
    @ObservationIgnored var lastLooks: [String: Task<String?, Never>] = [:]
    /// The changes whose whole files are being read, so they're read once.
    @ObservationIgnored var widening: String?

    /// Shows everything again, and the files around their changes, when other changes open.
    func reset(for key: String) {
        guard key != shownKey else { return }
        shownKey = key
        hidden = []
        wholeFiles = false
        pinned = nil
    }

    func ask(_ move: DiffMove) {
        self.move = move
        moves += 1
    }
}

/// What parsing a diff needs to know, read off the main thread as the engine parses.
enum DiffOptions {
    private static let key = "hidesWhitespace"
    private static let splitKey = "sideBySide"
    /// A driven run starts from the default and keeps nothing, since it runs as the same app as Sam's.
    private static let driving = ProcessInfo.processInfo.environment["REDPEN_STEPS"] != nil
    private static let hides = OSAllocatedUnfairLock(
        initialState: driving ? false : UserDefaults.standard.bool(forKey: key))

    private static let sideBySide = OSAllocatedUnfairLock(
        initialState: driving ? false : UserDefaults.standard.bool(forKey: splitKey))

    static var split: Bool {
        get { sideBySide.withLock { $0 } }
        set {
            sideBySide.withLock { $0 = newValue }
            if !driving { UserDefaults.standard.set(newValue, forKey: splitKey) }
        }
    }

    static var hidesWhitespace: Bool {
        get { hides.withLock { $0 } }
        set {
            hides.withLock { $0 = newValue }
            if !driving { UserDefaults.standard.set(newValue, forKey: key) }
        }
    }
}

/// The files of `patch` as the diff shows them: with changes only to whitespace shown as unchanged lines while Hide
/// Whitespace is on. Notes and Viewed files are still placed on the patch as it is.
func parseDiff(_ patch: String) -> [DiffFile] {
    let started = ContinuousClock.now
    let files = parsePatch(patch: DiffOptions.hidesWhitespace ? ignoreWhitespace(patch: patch) : patch)
    // Parsing and colouring, and bringing the rows across from Rust: what opening a large diff waits on.
    let rows = files.reduce(0) { $0 + $1.lines.count }
    FileHandle.standardError.write(Data("diff of \(rows) rows parsed and coloured in \(started.duration(to: .now))\n".utf8))
    return files
}

extension AppModel {
    /// Hides or shows changes only to whitespace, parsing what's shown again (`redisplay`): nothing is asked of git
    /// or the Forge, and the notes, kept on the patch as it is, stay where they are.
    func setHidesWhitespace(_ hides: Bool) async {
        guard diff.hidesWhitespace != hides else { return }
        diff.hidesWhitespace = hides
        await redisplay()
    }
}
