import SwiftUI

/// The menu bar extra's menu: how many pull requests are in the Review Queue, the first few of them, and a way into
/// the window for each.
struct MenuBarMenu: View {
    let model: AppModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    /// How many of the Review Queue's pull requests the menu lists.
    static let shown = 5

    var body: some View {
        let waiting = model.reviewQueue
        Text(waiting.isEmpty ? "Nothing to Review" : waiting.count == 1 ? "1 to Review" : "\(waiting.count) to Review")
        ForEach(waiting.prefix(Self.shown), id: \.key) { pull in
            Button {
                show(pull.key)
            } label: {
                Text(verbatim: "\(pull.repo)#\(pull.number)  \(pull.title)")
            }
        }
        if waiting.count > Self.shown {
            Button("Show All in the Review Queue") { show(nil) }
        }
        Divider()
        Button("Open Red Pen") { show(nil, keepPlace: true) }
        Button("Refresh") { AppCommands.run("queue.refresh", model) }
            .keyboardShortcut("r")
            .disabled(model.fetch.refreshing)
        Button("Settings…") {
            NSApp.activate()
            openSettings()
        }
        .keyboardShortcut(",")
        Divider()
        Button("Quit Red Pen") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }

    /// Brings the window forward on the Review Queue, with `key` selected.
    private func show(_ key: String?, keepPlace: Bool = false) {
        if !keepPlace {
            model.destination = .place(.review)
            model.search = ""
            if let key { model.selectedPull = key }
        }
        openWindow(id: "main")
        NSApp.activate()
    }
}

/// The extra's title: a count while anything's waiting on you, and nothing beside the icon when nothing is.
struct MenuBarLabel: View {
    let model: AppModel

    var body: some View {
        let count = model.reviewQueue.count
        if count > 0 {
            Label("\(count)", systemImage: "checkmark.bubble")
                .labelStyle(.titleAndIcon)
        } else {
            Image(systemName: "checkmark.bubble")
        }
    }
}

extension AppModel {
    /// The Review Queue's pull requests, as the menu bar lists them, whatever the window is showing.
    var reviewQueue: [PullRow] {
        sections.filter { Place.review.holds($0.kind) }.flatMap(\.pulls)
    }
}
