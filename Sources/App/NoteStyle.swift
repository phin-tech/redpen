import AppKit
import SwiftUI

/// How a note's words are set on the diff, from the settings file the GPUI app shares (`note_italic`, `note_font`,
/// `note_size`, `note_in_ink`). Notes stay blocks under their lines: a table row can't float beside its code without
/// covering what's under it, so the GPUI app's floating cards aren't offered.
@MainActor enum NoteWords {
    static let defaultStyle = NoteStyle(italic: true, font: "serif", size: .same, inInk: false)
    /// Read by the diff's cards as they're measured and drawn; `Noting.style` keeps it.
    static var style = defaultStyle

    /// The size of a note's words beside the code's 12 points.
    static var size: CGFloat {
        switch style.size {
        case .smaller: 11.5
        case .same: 13
        case .larger: 15
        }
    }

    /// The font of a note's words, slanted unless `upright`, as a tour's stop is.
    static func font(upright: Bool = false) -> NSFont {
        let size = size
        let base: NSFont = switch style.font {
        case "app": .systemFont(ofSize: size)
        case "code": .monospacedSystemFont(ofSize: size - 1, weight: .regular)
        case "serif":
            NSFont.systemFont(ofSize: size).fontDescriptor.withDesign(.serif)
                .flatMap { NSFont(descriptor: $0, size: size) } ?? .systemFont(ofSize: size)
        default:
            NSFontManager.shared.font(withFamily: style.font, traits: [], weight: 5, size: size)
                ?? .systemFont(ofSize: size)
        }
        guard style.italic, !upright else { return base }
        let slanted = base.fontDescriptor.withSymbolicTraits(base.fontDescriptor.symbolicTraits.union(.italic))
        return NSFont(descriptor: slanted, size: size) ?? NSFontManager.shared.convert(base, toHaveTrait: .italicFontMask)
    }

    /// The colour of a note's words: its ink's, or the text's own.
    static func color(ink: NSColor) -> NSColor {
        style.inInk ? ink : .labelColor
    }

    /// The families the font pop-up offers past the three that follow the app.
    static let families = NSFontManager.shared.availableFontFamilies
}

/// The fonts a note can be in, as the pop-up lists them.
private let presetFonts: [(key: String, title: String)] = [("app", "The App’s"), ("code", "The Code’s"), ("serif", "Serif")]

extension AppModel {
    /// Reads how notes are set, once, before the diff first draws one.
    func loadNoteStyle() async {
        guard let engine, !noting.styleLoaded else { return }
        noting.style = await engine.noteStyle()
        noting.styleLoaded = true
    }

    /// Keeps `style` in the settings file, and draws the notes with it.
    func setNoteStyle(_ style: NoteStyle) async {
        guard let engine else { return }
        do {
            try await engine.setNoteStyle(style)
            noting.style = style
        } catch {
            noting.said = said(error)
        }
    }
}

/// Settings › Reviewing › Notes: how a note's words are set.
struct NoteStyleSection: View {
    let model: AppModel

    var body: some View {
        let style = model.noting.style
        Section {
            Picker("Font", selection: binding(\.font)) {
                ForEach(presetFonts, id: \.key) { Text($0.title).tag($0.key) }
                Divider()
                ForEach(NoteWords.families, id: \.self) { Text($0).tag($0) }
            }
            Picker("Size", selection: binding(\.size)) {
                Text("Smaller").tag(NoteSizeChoice.smaller)
                Text("As the Code").tag(NoteSizeChoice.same)
                Text("Larger").tag(NoteSizeChoice.larger)
            }
            Toggle("Slanted, as handwriting is", isOn: binding(\.italic))
            Toggle("In their ink’s colour", isOn: binding(\.inInk))
        } header: {
            Text("Notes")
        } footer: {
            Text(verbatim: "Notes sit under their lines, \(style.italic ? "slanted" : "upright"). The GPUI app reads "
                + "these too.")
                .foregroundStyle(.secondary)
        }
        .task { await model.loadNoteStyle() }
    }

    private func binding<Value>(_ path: WritableKeyPath<NoteStyle, Value>) -> Binding<Value> {
        Binding(get: { model.noting.style[keyPath: path] }, set: { value in
            var style = model.noting.style
            style[keyPath: path] = value
            Task { await model.setNoteStyle(style) }
        })
    }
}
