import AppKit
import DottieKit
import SwiftUI

/// The agent's tour of the changes, in the inspector: what it's about, its diagram drawn by Dottie, and its stops,
/// each of which scrolls the diff to its lines.
struct TourPanel: View {
    let tour: TourView?
    /// For a pull request's tour, its threads and the agent asked in them; none for Local Changes'.
    var threads: TourThreads?
    let go: (TourStop) -> Void
    @State private var current: Int?

    var body: some View {
        if let tour {
            ScrollViewReader { proxy in
                List(selection: $current) {
                    Section {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(tour.title)
                                .font(.system(.title3, design: .serif).weight(.semibold))
                            Text(markdown(tour.summary)).foregroundStyle(.secondary)
                            Text("By \(tour.by)").font(.caption).foregroundStyle(.tertiary)
                        }
                        .padding(.vertical, 4)
                        .selectionDisabled()
                        if let diagram = tour.diagram {
                            DiagramView(diagram: diagram) { stop in pick(stop - 1, in: tour, proxy: proxy) }
                                .selectionDisabled()
                        }
                        ForEach(tour.watchOut, id: \.self) { warning in
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .symbolRenderingMode(.monochrome)
                                    .foregroundStyle(RedPenTheme.tourInk)
                                Text(markdown(warning))
                                    .font(.callout)
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 9)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(RedPenTheme.tourTint, in: .rect(cornerRadius: 6))
                            .overlay(alignment: .leading) {
                                UnevenRoundedRectangle(topLeadingRadius: 6, bottomLeadingRadius: 6)
                                    .fill(RedPenTheme.tourInk)
                                    .frame(width: 3)
                            }
                            .selectionDisabled()
                        }
                    }
                    ForEach(chapters(of: tour), id: \.title) { chapter in
                        Section(chapter.title) {
                            ForEach(chapter.stops, id: \.self) { index in
                                StopRow(number: index + 1, stop: tour.stops[index]).tag(index)
                                if current == index, let threads {
                                    threads.view(UInt32(index)).selectionDisabled()
                                }
                            }
                        }
                    }
                }
                .onChange(of: current) { _, index in
                    if let index, tour.stops.indices.contains(index) { go(tour.stops[index]) }
                    threads?.thread.selectedStop = index.map { UInt32($0) }
                }
                .onChange(of: threads?.thread.selectedStop) { _, stop in
                    if let stop, Int(stop) != current { pick(Int(stop), in: tour, proxy: proxy) }
                }
                .task(id: tour.id) { await threads?.thread.read(tour.id) }
            }
        } else if let threads, threads.isGenerating {
            VStack(spacing: 12) {
                ProgressView()
                    .controlSize(.regular)
                Text("Generating Tour…")
                    .font(.headline)
                Text(threads.liveStatus ?? "\(threads.agentName) is reading the changes and building a tour.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 20)
                HStack(spacing: 8) {
                    Button("Show Agent") { threads.showAgent() }
                        .controlSize(.small)
                    Button("Stop") { threads.stopGenerating() }
                        .controlSize(.small)
                        .tint(.red)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView {
                Label("No Tour", systemImage: "map")
            } description: {
                Text("Ask your agent for one: it makes it with `redpen tour`, and it shows here.")
            } actions: {
                if let threads, threads.canAsk {
                    Button("Ask for a Tour") { threads.askForTour() }
                        .buttonStyle(.borderedProminent)
                }
            }
        }
    }

    private func pick(_ index: Int, in tour: TourView, proxy: ScrollViewProxy) {
        guard tour.stops.indices.contains(index) else { return }
        current = index
        withAnimation { proxy.scrollTo(index, anchor: .center) }
    }

    private struct Chapter {
        var title: String
        var stops: [Int]
    }

    /// The stops under their chapters' headings, in order; stops before any chapter are under Stops.
    private func chapters(of tour: TourView) -> [Chapter] {
        var chapters: [Chapter] = []
        for (index, stop) in tour.stops.enumerated() {
            let title = stop.chapter ?? chapters.last?.title ?? "Stops"
            if chapters.last?.title == title {
                chapters[chapters.count - 1].stops.append(index)
            } else {
                chapters.append(Chapter(title: title, stops: [index]))
            }
        }
        return chapters
    }
}

struct StopRow: View {
    let number: Int
    let stop: TourStop

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text("\(number)")
                .font(.caption.monospacedDigit().weight(.semibold))
                .frame(width: 20, height: 20)
                .background(.tint.opacity(0.18), in: .circle)
            VStack(alignment: .leading, spacing: 3) {
                Text(stop.title).fontWeight(.medium)
                Text(location).font(.caption.monospaced()).foregroundStyle(.secondary)
                Text(markdown(stop.body)).font(.callout).foregroundStyle(.secondary).lineLimit(4)
                if let warning = stop.watchOut {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .symbolRenderingMode(.monochrome)
                            .foregroundStyle(Color.orange)
                        Text(markdown(warning))
                            .foregroundStyle(Color.orange)
                    }
                    .font(.callout)
                }
            }
        }
        .padding(.vertical, 3)
    }

    private var location: String {
        guard let line = stop.line else { return stop.path }
        return "\(stop.path):\(line)"
    }
}

private func markdown(_ text: String) -> AttributedString {
    let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
    return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
}

/// A tour's diagram, laid out and drawn by Dottie in its hand-drawn style. A box that names a stop goes to it.
/// Supports inline zoom (pinch or −/+), and expanding into a full-size zoomable sheet.
struct DiagramView: View {
    let diagram: TourDiagram
    let go: (Int) -> Void
    @Environment(\.colorScheme) private var colorScheme
    @State private var zoom: CGFloat = 1
    @State private var pinchBase: CGFloat?
    @State private var expanded = false

    private static let minZoom: CGFloat = 1
    private static let maxZoom: CGFloat = 3

    var body: some View {
        let drawing = DiagramDrawing(diagram)
        VStack(alignment: .leading, spacing: 6) {
            ZStack(alignment: .topTrailing) {
                GeometryReader { outer in
                    let fitWidth = max(outer.size.width, 1)
                    let fitHeight = fitWidth / drawing.aspect
                    let canvasWidth = fitWidth * zoom
                    let canvasHeight = fitHeight * zoom
                    ScrollView([.horizontal, .vertical], showsIndicators: zoom > 1.01) {
                        DiagramCanvas(drawing: drawing, size: CGSize(width: canvasWidth, height: canvasHeight),
                                      dark: colorScheme == .dark, go: go)
                    }
                    .frame(width: fitWidth, height: min(max(fitHeight, 90), zoom > 1.01 ? 260 : fitHeight))
                }
                .frame(minHeight: 90)
                .aspectRatio(zoom > 1.01 ? nil : drawing.aspect, contentMode: .fit)
                .frame(height: zoom > 1.01 ? 240 : nil)
                .gesture(
                    MagnifyGesture()
                        .onChanged { value in
                            let base = pinchBase ?? zoom
                            pinchBase = base
                            zoom = min(max(base * value.magnification, Self.minZoom), Self.maxZoom)
                        }
                        .onEnded { _ in pinchBase = nil }
                )

                HStack(spacing: 2) {
                    diagramButton("minus", help: "Zoom Out") {
                        withAnimation(.easeOut(duration: 0.14)) { zoom = max(Self.minZoom, zoom - 0.5) }
                    }
                    .disabled(zoom <= Self.minZoom + 0.01)
                    if zoom > 1.01 {
                        Button {
                            withAnimation(.easeOut(duration: 0.14)) { zoom = 1 }
                        } label: {
                            Text("\(Int((zoom * 100).rounded()))%")
                                .font(.caption2.monospacedDigit().weight(.medium))
                                .foregroundStyle(.secondary)
                                .padding(.horizontal, 4)
                        }
                        .buttonStyle(.plain)
                        .help("Reset Zoom")
                    }
                    diagramButton("plus", help: "Zoom In") {
                        withAnimation(.easeOut(duration: 0.14)) { zoom = min(Self.maxZoom, zoom + 0.5) }
                    }
                    .disabled(zoom >= Self.maxZoom - 0.01)
                    Divider().frame(height: 11).padding(.horizontal, 2)
                    diagramButton("arrow.up.left.and.arrow.down.right", help: "Expand Diagram") {
                        expanded = true
                    }
                }
                .padding(.horizontal, 5)
                .padding(.vertical, 3)
                .background(.ultraThinMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(.separator, lineWidth: 0.5))
                .padding(6)
            }
            .padding(6)
            .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))

            if let caption = diagram.caption {
                Text(caption).font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
        .sheet(isPresented: $expanded) {
            DiagramZoomSheet(diagram: diagram, drawing: drawing) { stop in
                expanded = false
                go(stop)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(diagram.caption ?? "Diagram of the changes")
    }

    private func diagramButton(_ symbol: String, help: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(width: 18, height: 18)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(help)
    }
}

private struct DiagramCanvas: View {
    let drawing: DiagramDrawing
    let size: CGSize
    let dark: Bool
    let go: (Int) -> Void

    var body: some View {
        Canvas { context, canvasSize in
            context.withCGContext { cg in
                drawing.draw(in: cg, size: canvasSize, dark: dark)
            }
        }
        .frame(width: size.width, height: size.height)
        .contentShape(Rectangle())
        .onTapGesture { point in
            if let stop = drawing.stop(at: point, size: size) { go(stop) }
        }
    }
}

/// Full-size zoomable & pannable diagram sheet; clicking any stop jumps straight to it in the tour and diff.
private struct DiagramZoomSheet: View {
    let diagram: TourDiagram
    let drawing: DiagramDrawing
    let go: (Int) -> Void
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss
    @State private var zoom: CGFloat = 1
    @State private var pinchBase: CGFloat?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Label("Tour Diagram", systemImage: "map")
                    .font(.headline)
                if let caption = diagram.caption {
                    Text(caption).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 8)
                HStack(spacing: 4) {
                    Button { zoom = max(0.5, zoom - 0.25) } label: { Image(systemName: "minus") }
                        .help("Zoom Out")
                        .keyboardShortcut("-", modifiers: .command)
                    Button("\(Int((zoom * 100).rounded()))%") { zoom = 1 }
                        .monospacedDigit()
                        .help("Fit to Window")
                        .keyboardShortcut("0", modifiers: .command)
                    Button { zoom = min(3.0, zoom + 0.25) } label: { Image(systemName: "plus") }
                        .help("Zoom In")
                        .keyboardShortcut("=", modifiers: .command)
                }
                .controlSize(.small)
                Button("Done") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(.bar)
            Divider()
            GeometryReader { geo in
                let pad: CGFloat = 24
                let availW = max(geo.size.width - pad * 2, 1)
                let availH = max(geo.size.height - pad * 2, 1)
                let fitScale = min(availW / drawing.naturalSize.width, availH / drawing.naturalSize.height)
                let w = drawing.naturalSize.width * fitScale * zoom
                let h = drawing.naturalSize.height * fitScale * zoom
                ScrollView([.horizontal, .vertical]) {
                    DiagramCanvas(drawing: drawing, size: CGSize(width: w, height: h),
                                  dark: colorScheme == .dark, go: go)
                        .padding(pad)
                        .frame(minWidth: geo.size.width, minHeight: geo.size.height)
                }
                .gesture(
                    MagnifyGesture()
                        .onChanged { value in
                            let base = pinchBase ?? zoom
                            pinchBase = base
                            zoom = min(max(base * value.magnification, 0.5), 3.0)
                        }
                        .onEnded { _ in pinchBase = nil }
                )
            }
            .background(Color(nsColor: .textBackgroundColor))
        }
        .frame(minWidth: 720, idealWidth: 920, minHeight: 460, idealHeight: 580)
    }
}

/// A Dottie page made from a tour's diagram, and where each box that names a stop ended up.
struct DiagramDrawing {
    private var document = DottieDocument()
    private var stops: [(frame: CGRect, stop: Int)] = []
    private let bounds: CGRect

    init(_ diagram: TourDiagram) {
        let nodes = diagram.nodes.map { node in
            DiagramOps.NodeSpec(
                key: node.id, text: [node.label, node.detail].compactMap(\.self).joined(separator: "\n"),
                fill: node.change.fill)
        }
        let edges = diagram.edges.map { edge in
            var look = DiagramOps.Look()
            if edge.dashed { look.dash = .dashed }
            return DiagramOps.EdgeSpec(from: edge.from, to: edge.to, label: edge.label, look: look)
        }
        let ids = (try? DiagramOps.build(&document, nodes: nodes, edges: edges, direction: .leftToRight)) ?? [:]
        let index = document.elementIndex
        stops = diagram.nodes.compactMap { node in
            guard let stop = node.stop, let id = ids[node.id], let element = index[id] else { return nil }
            return (element.frame, Int(stop))
        }
        bounds = Exporter.bounds(of: document, padding: 12)
    }

    var aspect: CGFloat { bounds.height > 0 ? bounds.width / bounds.height : 2 }
    var naturalSize: CGSize { CGSize(width: max(bounds.width, 1), height: max(bounds.height, 1)) }

    private func scale(for size: CGSize) -> CGFloat {
        min(size.width / max(bounds.width, 1), size.height / max(bounds.height, 1))
    }

    func draw(in context: CGContext, size: CGSize, dark: Bool) {
        let scale = scale(for: size)
        context.saveGState()
        context.scaleBy(x: scale, y: scale)
        context.translateBy(x: -bounds.minX, y: -bounds.minY)
        let ink = dark ? RGBA(r: 0.92, g: 0.92, b: 0.94) : RGBA(r: 0.12, g: 0.12, b: 0.13)
        Renderer.draw(document, in: context, ink: ink)
        context.restoreGState()
    }

    func stop(at point: CGPoint, size: CGSize) -> Int? {
        let scale = scale(for: size)
        let model = CGPoint(x: point.x / scale + bounds.minX, y: point.y / scale + bounds.minY)
        return stops.first { $0.frame.contains(model) }?.stop
    }
}

extension NodeChange {
    /// What a box is filled with: green for what's new, amber for what's changed, red for what's gone.
    var fill: RGBA? {
        switch self {
        case .context: nil
        case .added: RGBA(r: 0.20, g: 0.70, b: 0.35, a: 0.30)
        case .changed: RGBA(r: 0.95, g: 0.65, b: 0.10, a: 0.30)
        case .removed: RGBA(r: 0.90, g: 0.25, b: 0.25, a: 0.30)
        }
    }
}
