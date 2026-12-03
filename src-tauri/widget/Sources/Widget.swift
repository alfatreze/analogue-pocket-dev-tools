import SwiftUI
import WidgetKit

struct Provider: TimelineProvider {
    func placeholder(in context: Context) -> FitEntry {
        FitEntry(date: Date(), snapshot: Provider.sample, focus: 0)
    }

    func getSnapshot(in context: Context, completion: @escaping (FitEntry) -> Void) {
        let snap = context.isPreview ? Provider.sample : SnapshotStore.load()
        completion(FitEntry(date: Date(), snapshot: snap, focus: 0))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<FitEntry>) -> Void) {
        let now = Date()
        let snap = SnapshotStore.load()
        let count = snap?.jobs.count ?? 0
        let steps = count > 1 ? Rotation.steps : 1
        let entries = (0..<steps).map { step in
            FitEntry(
                date: now.addingTimeInterval(Double(step) * Rotation.secondsPerFit),
                snapshot: snap,
                focus: Rotation.focus(step: step, count: count)
            )
        }
        completion(Timeline(entries: entries, policy: .after(now.addingTimeInterval(5 * 60))))
    }

    static let sample = FitSnapshot(
        version: FitSnapshot.supportedVersion, updatedAt: Int64(Date().timeIntervalSince1970), reachable: true, error: nil,
        running: 2, queued: 1,
        jobs: [
            FitJob(id: "fit-1", name: "alpha", state: "running", phase: "Fitter", progress: 0.62, etaSecs: 840,
                   elapsedSecs: 572, itemsDone: 3, itemsTotal: 8, errorSeen: false, waitingOn: nil,
                   phases: [FitPhase(label: "Synthesis", state: "done", elapsedSecs: 250),
                            FitPhase(label: "Fitter", state: "running", elapsedSecs: 322),
                            FitPhase(label: "Timing", state: "pending", elapsedSecs: nil),
                            FitPhase(label: "Assembler", state: "pending", elapsedSecs: nil)]),
            FitJob(id: "fit-2", name: "beta", state: "running", phase: "Synthesis", progress: 0.2, etaSecs: 2400,
                   elapsedSecs: 180, itemsDone: nil, itemsTotal: nil, errorSeen: false, waitingOn: nil, phases: []),
        ])
}

struct EntryView: View {
    @Environment(\.widgetFamily) private var family
    let entry: FitEntry

    var body: some View {
        switch family {
        case .systemSmall: SmallView(entry: entry)
        case .systemMedium: MediumView(entry: entry)
        default: LargeView(entry: entry)
        }
    }
}

struct QuartusFitsWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "QuartusFits", provider: Provider()) { entry in
            EntryView(entry: entry).containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Quartus fits")
        .description("The fits running on your Quartus VM.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

@main
struct QuartusWidgetBundle: WidgetBundle {
    var body: some Widget { QuartusFitsWidget() }
}
