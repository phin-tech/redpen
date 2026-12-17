import SwiftUI

/// Which tab is active inside the unified right inspector (`Tour | Agent`).
enum InspectorTab: String, CaseIterable {
    case tour
    case agent
}

/// The single right-hand inspector for the window: switches between the Agent's Tour (when viewing changes) and the
/// Agent conversation, avoiding two nested inspectors side-by-side.
struct ReviewInspector: View {
    @Bindable var model: AppModel

    private var canShowTour: Bool {
        (model.showsPullChanges || model.showsLocalChanges) && model.changes != nil
    }

    private var activeTab: InspectorTab {
        if canShowTour {
            return model.inspectorTab
        }
        return .agent
    }

    var body: some View {
        VStack(spacing: 0) {
            if canShowTour {
                HStack(spacing: 8) {
                    Picker("Inspector", selection: Binding(
                        get: { activeTab },
                        set: { tab in
                            model.inspectorTab = tab
                            if tab == .tour {
                                model.showsTour = true
                            } else {
                                model.agent.shown = true
                            }
                        }
                    )) {
                        Text(tourTabTitle).tag(InspectorTab.tour)
                        Text("Agent").tag(InspectorTab.agent)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                }
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity)
                .frame(height: 52)
                .background(RedPenTheme.chromeBg)
                .overlay(alignment: .bottom) {
                    Rectangle().fill(RedPenTheme.hairline).frame(height: 1)
                }
            }

            Group {
                if activeTab == .tour, let changes = model.changes {
                    TourPanel(
                        tour: changes.tour,
                        threads: changes.subject.pull == nil ? nil : TourThreads(model: model, changes: changes)
                    ) { stop in
                        model.go(to: stop)
                    }
                } else {
                    AgentPanel(model: model)
                        .environment(\.openURL, OpenURLAction { model.around.handle($0, in: model) })
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .inspectorColumnWidth(min: 280, ideal: 336, max: 520)
    }

    private var tourTabTitle: String {
        if let count = model.changes?.tour?.stops.count, count > 0 {
            return "Tour (\(count))"
        }
        return "Tour"
    }
}
