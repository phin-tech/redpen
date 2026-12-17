import Markdown
import SwiftUI

/// GitHub-flavoured Markdown as native text: headings, lists, quotes, code blocks and tables as blocks, and what's
/// inside a paragraph (emphasis, code, links) by Foundation's own inline parser.
struct MarkdownView: View {
    private let blocks: [Block]

    init(_ source: String) {
        blocks = Document(parsing: source, options: [.parseBlockDirectives]).children.compactMap(Block.init)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(blocks.indices, id: \.self) { index in
                BlockView(block: blocks[index])
            }
        }
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
        // The Mac's text styles don't follow a size, so the text size chosen (`Shell.swift`) sets the body's.
        .font(.system(size: 13 * NativeState.shared.stored.textSize))
    }
}

/// One block of a document, read once, so drawing it again doesn't parse again.
indirect enum Block {
    case heading(level: Int, text: AttributedString)
    case paragraph(AttributedString)
    case list(ordered: Bool, start: Int, items: [[Block]], checks: [Bool?])
    case quote([Block])
    case code(language: String?, text: String)
    case table(head: [AttributedString], rows: [[AttributedString]])
    case rule

    init?(_ markup: Markup) {
        switch markup {
        case let heading as Heading:
            self = .heading(level: heading.level, text: inline(heading))
        case let paragraph as Paragraph:
            self = .paragraph(inline(paragraph))
        case let list as UnorderedList:
            self = .list(
                ordered: false, start: 1, items: list.listItems.map { $0.children.compactMap(Block.init) },
                checks: list.listItems.map(\.checked))
        case let list as OrderedList:
            self = .list(
                ordered: true, start: Int(list.startIndex), items: list.listItems.map { $0.children.compactMap(Block.init) },
                checks: list.listItems.map(\.checked))
        case let quote as BlockQuote:
            self = .quote(quote.children.compactMap(Block.init))
        case let code as CodeBlock:
            self = .code(language: code.language, text: code.code.trimmingCharacters(in: .newlines))
        case let html as HTMLBlock:
            // Comments are what a template leaves behind; other HTML is shown as written.
            let text = html.rawHTML.trimmingCharacters(in: .whitespacesAndNewlines)
            if text.hasPrefix("<!--") { return nil }
            self = .code(language: "html", text: text)
        case let table as Markdown.Table:
            self = .table(
                head: table.head.cells.map { inline($0) },
                rows: table.body.rows.map { $0.cells.map { inline($0) } })
        case is ThematicBreak:
            self = .rule
        default:
            return nil
        }
    }
}

extension ListItem {
    fileprivate var checked: Bool? {
        switch checkbox {
        case .checked: true
        case .unchecked: false
        case nil: nil
        }
    }
}

/// What's inside a block, as styled text: its Markdown written out again and read by Foundation's inline parser.
private func inline(_ markup: Markup) -> AttributedString {
    let source = markup.children.map { $0.format() }.joined()
    let options = AttributedString.MarkdownParsingOptions(
        interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible)
    var text = (try? AttributedString(markdown: source, options: options)) ?? AttributedString(source)
    for run in text.runs where run.inlinePresentationIntent?.contains(.code) == true {
        // Monospaced at the size around it, which SwiftUI gives code by itself.
        text[run.range].backgroundColor = Color.secondary.opacity(0.12)
    }
    return text
}

private struct BlockView: View {
    let block: Block
    private var scale: CGFloat { NativeState.shared.stored.textSize }

    var body: some View {
        switch block {
        case .heading(let level, let text):
            SwiftUI.Text(text)
                .font(.system(size: (level == 1 ? 17 : level == 2 ? 15 : 13) * scale, weight: .semibold))
                .padding(.top, level <= 2 ? 6 : 2)
        case .paragraph(let text):
            SwiftUI.Text(text).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
        case .list(let ordered, let start, let items, let checks):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Group {
                            if let checked = checks[index] {
                                SwiftUI.Image(systemName: checked ? "checkmark.square.fill" : "square")
                                    .foregroundStyle(checked ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                            } else if ordered {
                                SwiftUI.Text("\(start + index).").monospacedDigit()
                            } else {
                                SwiftUI.Text("•")
                            }
                        }
                        .foregroundStyle(.secondary)
                        .frame(minWidth: 16, alignment: .trailing)
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(items[index].indices, id: \.self) { inner in
                                BlockView(block: items[index][inner])
                            }
                        }
                    }
                }
            }
        case .quote(let blocks):
            HStack(spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5).fill(.quaternary).frame(width: 3)
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(blocks.indices, id: \.self) { BlockView(block: blocks[$0]) }
                }
                .foregroundStyle(.secondary)
            }
        case .code(_, let text):
            ScrollView(.horizontal) {
                SwiftUI.Text(text)
                    .font(.system(size: 12 * scale, design: .monospaced))
                    .padding(10)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 6))
        case .table(let head, let rows):
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 6) {
                GridRow { ForEach(head.indices, id: \.self) { SwiftUI.Text(head[$0]).fontWeight(.semibold) } }
                Divider()
                ForEach(rows.indices, id: \.self) { row in
                    GridRow { ForEach(rows[row].indices, id: \.self) { SwiftUI.Text(rows[row][$0]) } }
                }
            }
            .padding(10)
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
        case .rule:
            Divider()
        }
    }
}
