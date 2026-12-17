import SwiftUI

/// The Saved Searches, under Places in the sidebar, each with how many pull requests it finds.
struct SavedSearchesSection: View {
    let model: AppModel

    var body: some View {
        Section("Saved Searches") {
            ForEach(model.lists.searches, id: \.name) { search in
                Label(search.name, systemImage: "magnifyingglass")
                    .badge(Int(search.count))
                    .help(search.query)
                    .tag(Destination.search(search.name))
                    .contextMenu {
                        if let trigger = AppCommands.command("lists.create-trigger") {
                            CommandItem(command: trigger, context: CommandContext(model: model, search: search.name), symbol: true)
                        }
                        if let delete = AppCommands.command("lists.delete-search") {
                            CommandItem(command: delete, context: CommandContext(model: model, search: search.name), symbol: true)
                        }
                    }
            }
            CommandButton(id: "lists.save-search", model: model, symbol: "plus")
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
        }
    }
}

/// A list's heading: the list, and the repository, author or label its rows are grouped under.
struct SectionHeading: View {
    let section: QueueSection

    private var needsAttention: Bool {
        section.kind == .review || section.kind == .yourMove
    }

    var body: some View {
        HStack(spacing: 6) {
            if needsAttention {
                Circle()
                    .fill(RedPenTheme.vermilion)
                    .frame(width: 6, height: 6)
            }
            if let group = section.group {
                Text(group)
                Text(section.title).foregroundStyle(.tertiary)
            } else {
                Text(section.title)
            }
        }
    }
}

/// The search field's suggestions for the word being typed, each chosen as a token.
struct FilterSuggestions: View {
    let model: AppModel

    var body: some View {
        ForEach(model.suggested, id: \.text) { suggestion in
            Label {
                HStack {
                    Text(suggestion.label)
                    if suggestion.label != suggestion.value {
                        Text(suggestion.text).foregroundStyle(.secondary)
                    }
                }
            } icon: {
                Image(systemName: symbol(suggestion.key))
            }
            .searchCompletion(token(suggestion))
        }
    }

    private func token(_ suggestion: FilterSuggestion) -> FilterToken {
        FilterToken(key: suggestion.key, value: suggestion.value, negated: suggestion.text.hasPrefix("-"),
                    text: suggestion.text)
    }

    private func symbol(_ key: String) -> String {
        switch key {
        case "repo": "folder"
        case "org": "building.2"
        case "author": "person"
        case "label": "tag"
        case "topic": "number"
        case "mark": "bookmark"
        case "sort": "arrow.up.arrow.down"
        case "group": "square.stack.3d.up"
        default: "line.3.horizontal.decrease.circle"
        }
    }
}

/// A filter token in the search field.
struct TokenLabel: View {
    let token: FilterToken

    var body: some View {
        Text(token.text)
    }
}

/// Asks a name for the search field's filter, and keeps it as a Saved Search.
struct SaveSearchSheet: View {
    let model: AppModel
    @State private var name = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            TextField("Name", text: $name, prompt: Text("Failing on the API"))
            LabeledContent("Filter") {
                Text(model.filterText).font(.body.monospaced()).textSelection(.enabled)
            }
            Text("Kept in the settings file, so Red Pen lists it too.")
                .font(.callout).foregroundStyle(.secondary)
        }
        .formStyle(.grouped)
        .frame(width: 420)
        .safeAreaInset(edge: .bottom) {
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save") {
                    let name = name
                    dismiss()
                    Task { await model.saveSearch(named: name) }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding()
        }
        .onAppear { name = model.savedSearch?.name ?? "" }
    }
}

/// Chooses when a Snooze or an Exclude ends: a preset, a day and time on the calendar, or a time typed as Red Pen
/// reads them (`fri 3pm`, `+2h`, `next mon`).
struct UntilSheet: View {
    let model: AppModel
    let choice: UntilChoice
    @State private var date = UntilSheet.tomorrowMorning
    @State private var typed = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(title).font(.headline)
            HStack(spacing: 8) {
                ForEach(presets, id: \.0) { preset in
                    Button(preset.0) { finish(preset.1) }
                }
            }
            HStack(alignment: .top, spacing: 16) {
                DatePicker("Day", selection: $date, in: Date()..., displayedComponents: .date)
                    .datePickerStyle(.graphical)
                    .labelsHidden()
                VStack(alignment: .leading, spacing: 10) {
                    DatePicker("Time", selection: $date, displayedComponents: .hourAndMinute)
                    TextField("Or type a time", text: $typed, prompt: Text("fri 3pm, +2h, next mon"))
                        .onChange(of: typed) { _, text in
                            if let at = readWhen(text: text) {
                                date = Date(timeIntervalSince1970: TimeInterval(at))
                            }
                        }
                        .onSubmit { if typedTime != nil { finish(nil) } }
                    Group {
                        if !typed.isEmpty && typedTime == nil {
                            Text("Not a time to come.").foregroundStyle(.red)
                        } else {
                            Text(date, format: .dateTime.weekday(.wide).day().month().hour().minute())
                                .foregroundStyle(.secondary)
                        }
                    }
                    .font(.callout)
                }
                .frame(width: 200)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(verb) { finish(nil) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(date <= Date() || (!typed.isEmpty && typedTime == nil))
            }
        }
        .padding(20)
        .frame(width: 500)
    }

    private static var tomorrowMorning: Date {
        let calendar = Calendar.current
        let tomorrow = calendar.date(byAdding: .day, value: 1, to: Date()) ?? Date()
        return calendar.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) ?? tomorrow
    }

    private var typedTime: Int64? { typed.isEmpty ? nil : readWhen(text: typed) }

    private var title: String {
        switch choice {
        case .snooze(let pull): "Snooze “\(pull.title)” Until"
        case .exclude(let repo): "Exclude \(repo) Until"
        }
    }

    private var verb: String {
        if case .exclude = choice { "Exclude" } else { "Snooze" }
    }

    /// The presets, as the menus offer them.
    private var presets: [(String, Preset)] {
        switch choice {
        case .snooze:
            [("For 3 Hours", .snooze(.later)), ("Until Tomorrow", .snooze(.tomorrow)),
             ("Until Monday", .snooze(.monday))]
        case .exclude:
            [("For a Day", .exclude(.day)), ("For a Week", .exclude(.week)), ("For a Month", .exclude(.month)),
             ("For Good", .exclude(.good))]
        }
    }

    enum Preset {
        case snooze(Snooze)
        case exclude(ExcludeSpan)
    }

    /// Snoozes or excludes until `preset`, or with none the time chosen.
    private func finish(_ preset: Preset?) {
        let at = Int64(date.timeIntervalSince1970)
        dismiss()
        Task {
            switch (choice, preset) {
            case (.snooze(let pull), .snooze(let snooze)): await model.hold(pull, snooze)
            case (.snooze(let pull), _): await model.hold(pull, .at(until: at))
            case (.exclude(let repo), .exclude(let span)): await model.exclude(repo, span)
            case (.exclude(let repo), _): await model.exclude(repo, .until(at: at))
            }
        }
    }
}

extension View {
    /// The lists' sheets.
    func listsSheets(_ model: AppModel) -> some View {
        self
            .sheet(isPresented: Bindable(model.lists).savingSearch) { SaveSearchSheet(model: model) }
            .sheet(item: Bindable(model.lists).choosing) { UntilSheet(model: model, choice: $0) }
            .task(id: model.filterText) { await model.refreshShown() }
    }
}
