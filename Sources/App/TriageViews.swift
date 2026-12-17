import SwiftUI

/// A mark on a pull request, as Finder shows a tag: a coloured dot and its words. The usual marks each have a colour;
/// a word of your own is grey.
struct MarkChip: View {
    let mark: PullMark

    var body: some View {
        HStack(spacing: 3) {
            Circle().fill(MarkChip.color(mark.word)).frame(width: 7, height: 7)
            Text(mark.said).font(.caption).lineLimit(1)
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 1)
        .background(MarkChip.color(mark.word).opacity(0.14), in: .capsule)
        .help("Marked “\(mark.said)”: mark:\(mark.word) finds it")
    }

    static func color(_ word: String) -> Color {
        switch word {
        case "waiting-for-author": .orange
        case "waiting-on-review": .blue
        case "blocked": .red
        case "needs-testing": .purple
        case "reviewed": .green
        default: .gray
        }
    }
}

/// What a row adds to its last line: where it is in a stack, unless its reason says so already, and your marks.
struct RowTriage: View {
    let pull: PullRow

    var body: some View {
        if let stack = pull.stack, !pull.reason.contains(stack.said) {
            Label("\(stack.position) of \(stack.numbers.count)", systemImage: "square.stack.3d.up")
                .font(.caption)
                .foregroundStyle(.secondary)
                .labelStyle(.titleAndIcon)
                .lineLimit(1)
                .fixedSize()
                .help(stack.said.prefix(1).uppercased() + stack.said.dropFirst())
        }
        ForEach(pull.marks.prefix(2), id: \.word) { MarkChip(mark: $0) }
        if pull.marks.count > 2 {
            Text("+\(pull.marks.count - 2)").font(.caption).foregroundStyle(.secondary)
        }
    }
}

/// A pull request's marks and stack, under its title: each mark, and the stack from the bottom up, with a button for
/// each of the others to go to it.
struct PullFacts: View {
    let model: AppModel
    let pull: PullRow

    var body: some View {
        if !pull.marks.isEmpty {
            HStack(spacing: 6) {
                Text("Marked").foregroundStyle(.secondary)
                ForEach(pull.marks, id: \.word) { MarkChip(mark: $0) }
                CommandButton(id: "mark.other", model: model, title: "Mark…", symbol: "tag")
                    .buttonStyle(.borderless)
                    .labelStyle(.iconOnly)
                    .help("Mark… (⌃⌘M)")
            }
        }
        if let stack = pull.stack {
            HStack(spacing: 4) {
                Label(stack.githubNumber.map { "GitHub’s stack \($0)" } ?? "Stack", systemImage: "square.stack.3d.up")
                    .foregroundStyle(.secondary)
                ForEach(Array(stack.numbers.enumerated()), id: \.offset) { at, number in
                    if at > 0 { Image(systemName: "arrow.right").font(.caption2).foregroundStyle(.tertiary) }
                    stop(number, key: stack.keys[at], merged: stack.merged.contains(number))
                }
                if let url = stack.githubUrl {
                    Button("Open", systemImage: "arrow.up.forward.square") { CommandActions.open(url) }
                        .buttonStyle(.borderless)
                        .labelStyle(.iconOnly)
                        .help("Open the stack on GitHub")
                }
            }
            .font(.callout)
            .help(stack.said.prefix(1).uppercased() + stack.said.dropFirst())
        }
    }

    @ViewBuilder private func stop(_ number: UInt64, key: String, merged: Bool) -> some View {
        if key == pull.key {
            Text(verbatim: "#\(number)")
                .font(.caption.monospacedDigit().weight(.semibold))
                .foregroundStyle(Color.accentColor)
                .padding(.horizontal, 6.5)
                .padding(.vertical, 2)
                .background(Color.accentColor.opacity(0.14), in: Capsule())
                .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.28), lineWidth: 0.5))
        } else if merged {
            Text(verbatim: "#\(number) merged")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.tertiary)
                .padding(.horizontal, 6.5)
                .padding(.vertical, 2)
                .background(Color.primary.opacity(0.04), in: Capsule())
        } else if let other = model.sections.lazy.flatMap(\.pulls).first(where: { $0.key == key }) {
            Button {
                model.go(to: other)
            } label: {
                Text(verbatim: "#\(number)")
                    .font(.caption.monospacedDigit().weight(.medium))
                    .foregroundStyle(.primary)
                    .padding(.horizontal, 6.5)
                    .padding(.vertical, 2)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                    .overlay(Capsule().strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.5))
            }
            .buttonStyle(.plain)
            .help(other.title)
        } else {
            Text(verbatim: "#\(number)")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
                .padding(.horizontal, 6.5)
                .padding(.vertical, 2)
                .background(Color.primary.opacity(0.04), in: Capsule())
                .help("Not in the lists")
        }
    }
}

/// Mark…: a word of your own, or one of the marks there are, put on the pull request or taken off it.
struct MarkSheet: View {
    let model: AppModel
    let pull: PullRow
    @State private var typed = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Mark “\(pull.title)”").font(.headline).lineLimit(1)
            TextField("A word of your own", text: $typed, prompt: Text("Type a word, or choose one below"))
                .onSubmit(markTyped)
            chips("On It", pull.marks)
            chips("Others", model.triage.offered.filter { !pull.has(mark: $0.word) })
            Text("A mark is yours alone, kept in Red Pen. mark:word in the search field finds what has it.")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Mark", action: markTyped)
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(readMark(typed: typed) == nil)
            }
        }
        .padding(20)
        .frame(width: 420)
    }

    /// A row of marks, each toggled by a click: those on it come off, the others go on.
    @ViewBuilder private func chips(_ title: String, _ marks: [PullMark]) -> some View {
        if !marks.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text(title).font(.caption).foregroundStyle(.secondary)
                WrapLayout(spacing: 6) {
                    ForEach(marks, id: \.word) { mark in
                        Button { toggle(mark.word) } label: { MarkChip(mark: mark) }
                            .buttonStyle(.plain)
                    }
                }
            }
        }
    }

    private func markTyped() {
        guard let word = readMark(typed: typed) else { return }
        toggle(word)
    }

    private func toggle(_ word: String) {
        dismiss()
        Task { await model.toggleMark(word, on: pull) }
    }
}

// MARK: Settings › Accounts

/// The organizations an Account is kept to, typed as words; Return keeps them and fetches what they bring.
struct OrgsField: View {
    let model: AppModel
    let account: AccountRow
    @State private var typed = ""

    var body: some View {
        TextField("Organizations", text: $typed, prompt: Text("Every one, or only these: acme acme-labs"))
            .onSubmit(keep)
            .onAppear { typed = account.orgs.joined(separator: " ") }
            .help("Pull requests come only from these organizations’ repositories, and any you follow or pick.")
    }

    private func keep() {
        guard typed.split(whereSeparator: \.isWhitespace) != account.orgs.map({ Substring($0) }) else { return }
        Task { await model.setOrgs(typed, of: account.id) }
    }
}

/// Repositories followed: their open pull requests are under Following, even when they ask nothing of you.
struct FollowingSection: View {
    let model: AppModel
    @State private var typed = ""
    @State private var through: Int64?
    @State private var problem: String?

    var body: some View {
        let accounts = model.preferences.accounts
        let several = accounts.count > 1
        Section {
            let follows = accounts.flatMap { account in account.follows.map { (account, $0) } }
            if follows.isEmpty {
                Text("None yet. Follow one here, or from a pull request’s menu.").foregroundStyle(.secondary)
            }
            ForEach(follows, id: \.1) { account, repo in
                HStack {
                    Text(repo)
                    Spacer()
                    if several { Text(verbatim: "\(account.login) @ \(account.host)").foregroundStyle(.secondary) }
                    Button("Unfollow") { Task { await model.unfollow(repo, through: account.id) } }
                }
            }
            HStack {
                TextField("Follow", text: $typed, prompt: Text("owner/name, or its address"))
                    .onSubmit(follow)
                if several {
                    Picker("Through", selection: $through) {
                        ForEach(accounts, id: \.id) { Text(verbatim: "\($0.login) @ \($0.host)").tag(Optional($0.id)) }
                    }
                    .labelsHidden()
                    .fixedSize()
                }
                Button("Follow", action: follow)
                    .disabled(typed.trimmingCharacters(in: .whitespaces).isEmpty || accounts.isEmpty)
            }
            if let problem {
                Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }
        } header: {
            Text("Following")
        } footer: {
            Text("Open pull requests in these show under Following, even when they ask nothing of you.")
                .foregroundStyle(.secondary)
        }
    }

    private func follow() {
        let repo = typed
        Task {
            problem = await model.follow(repo, through: through ?? model.preferences.accounts.first?.id)
            if problem == nil { typed = "" }
        }
    }
}

extension View {
    /// The lists' second part's sheet: Mark….
    func triageSheets(_ model: AppModel) -> some View {
        sheet(isPresented: Binding(get: { model.triage.marking != nil },
                                   set: { if !$0 { model.triage.marking = nil } })) {
            if let pull = model.triage.marking { MarkSheet(model: model, pull: pull) }
        }
    }
}
