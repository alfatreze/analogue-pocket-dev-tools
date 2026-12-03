import SwiftUI
import WidgetKit

struct FitEntry: TimelineEntry {
    let date: Date
    /// nil when the app has not written a snapshot (widget data is switched off in Settings).
    let snapshot: FitSnapshot?
    let focus: Int

    var jobs: [FitJob] { snapshot?.jobs ?? [] }
    var job: FitJob? { jobs.isEmpty ? nil : jobs[min(max(focus, 0), jobs.count - 1)] }
}

private func segmentColor(_ state: String, error: Bool) -> Color {
    switch state {
    case "done": return .accentColor
    case "running": return error ? .orange : .accentColor.opacity(0.55)
    case "failed": return .red
    default: return .secondary.opacity(0.25)
    }
}

/// One segment per phase; falls back to ten segments filled by progress.
struct SegmentedBar: View {
    let job: FitJob
    var height: CGFloat = 8

    private var states: [String] {
        if !job.phases.isEmpty { return job.phases.map(\.state) }
        let filled = Int(((job.progress ?? 0) * 10).rounded(.down))
        return (0..<10).map { $0 < filled ? "done" : ($0 == filled && job.isRunning ? "running" : "pending") }
    }

    var body: some View {
        HStack(spacing: 3) {
            ForEach(Array(states.enumerated()), id: \.offset) { _, s in
                RoundedRectangle(cornerRadius: height / 2)
                    .fill(segmentColor(s, error: job.errorSeen))
                    .frame(height: height)
            }
        }
        .accessibilityElement()
        .accessibilityLabel("Progress \(Format.percent(job.progress) ?? "unknown")")
    }
}

struct Dots: View {
    let count: Int
    let focus: Int

    var body: some View {
        if count > 1 {
            HStack(spacing: 5) {
                ForEach(0..<min(count, 8), id: \.self) { i in
                    Circle()
                        .fill(i == focus ? Color.primary : Color.secondary.opacity(0.35))
                        .frame(width: 6, height: 6)
                }
            }
            .accessibilityLabel("Fit \(focus + 1) of \(count)")
        }
    }
}

private struct Header: View {
    let entry: FitEntry
    /// Small widget: counts only, so the line never wraps.
    var compact = false
    var body: some View {
        HStack {
            Text("Quartus fits").font(.caption).foregroundStyle(.secondary)
            Spacer()
            if let s = entry.snapshot, s.reachable {
                Text(compact || s.queued == 0 ? "\(s.running) running" : "\(s.running) running · \(s.queued) queued")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
    }
}

private struct Footer: View {
    let entry: FitEntry
    var body: some View {
        if let s = entry.snapshot, Staleness.isStale(s, now: entry.date) {
            HStack(spacing: 3) {
                Image(systemName: "clock").font(.caption2)
                Text("Updated").font(.caption2)
                Text(Date(timeIntervalSince1970: TimeInterval(s.updatedAt)), style: .relative)
                    .font(.caption2)
                Text("ago").font(.caption2)
            }
            .foregroundStyle(.orange)
        }
    }
}

/// Shown instead of a fit: data off, VM unreachable, or nothing running.
private struct Message: View {
    let entry: FitEntry
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Header(entry: entry)
            Spacer()
            if entry.snapshot == nil {
                Text("Widget data is off").font(.headline)
                Text("Turn on “Share Quartus fits with the widget” in Settings.")
                    .font(.caption).foregroundStyle(.secondary)
            } else if entry.snapshot?.reachable == false {
                Label("VM unreachable", systemImage: "exclamationmark.triangle").font(.headline)
                    .foregroundStyle(.orange)
                if let e = entry.snapshot?.error {
                    Text(e).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                }
            } else {
                Label("No fits running", systemImage: "checkmark.circle").font(.headline)
            }
            Spacer()
            Footer(entry: entry)
        }
    }
}

struct SmallView: View {
    let entry: FitEntry
    var body: some View {
        if let job = entry.job {
            VStack(alignment: .leading, spacing: 6) {
                Header(entry: entry, compact: true)
                Spacer(minLength: 0)
                Text(job.name).font(.headline).lineLimit(1)
                Text(job.isRunning ? (job.phase ?? "Starting") : "Queued")
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                SegmentedBar(job: job)
                HStack {
                    Text(Format.eta(job.etaSecs).map { "\($0) est" } ?? " ").font(.caption2)
                    Spacer()
                    Text(Format.percent(job.progress) ?? "").font(.caption2).foregroundStyle(.secondary)
                }
                HStack {
                    Dots(count: entry.jobs.count, focus: entry.focus)
                    Spacer()
                    if job.errorSeen { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).font(.caption2) }
                }
                .frame(height: 10)
            }
        } else {
            Message(entry: entry)
        }
    }
}

private struct PhaseChips: View {
    let job: FitJob
    var body: some View {
        HStack(spacing: 5) {
            ForEach(Array(job.phases.enumerated()), id: \.offset) { _, p in
                Text(p.label)
                    .font(.caption2)
                    .padding(.horizontal, 7).padding(.vertical, 2)
                    .background(chipBackground(p.state), in: Capsule())
                    .foregroundStyle(p.state == "pending" ? Color.secondary : Color.primary)
                    .lineLimit(1)
            }
        }
    }

    private func chipBackground(_ state: String) -> Color {
        switch state {
        case "done": return .green.opacity(0.25)
        case "running": return job.errorSeen ? .orange.opacity(0.3) : .accentColor.opacity(0.3)
        case "failed": return .red.opacity(0.3)
        default: return .secondary.opacity(0.15)
        }
    }
}

struct MediumView: View {
    let entry: FitEntry
    var body: some View {
        if let job = entry.job {
            VStack(alignment: .leading, spacing: 8) {
                Header(entry: entry)
                HStack {
                    Text(job.name).font(.headline).lineLimit(1)
                    if job.errorSeen { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).font(.caption) }
                    Spacer()
                    Dots(count: entry.jobs.count, focus: entry.focus)
                }
                if job.phases.isEmpty {
                    Text(job.isRunning ? (job.phase ?? "Starting") : "Queued\(job.waitingOn.map { ", waiting on \($0)" } ?? "")")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                } else {
                    PhaseChips(job: job)
                }
                SegmentedBar(job: job)
                HStack(alignment: .firstTextBaseline) {
                    Text(Format.percent(job.progress) ?? "—").font(.title3).bold()
                    Spacer()
                    Text([Format.eta(job.etaSecs).map { "\($0) est" }, Format.items(job.itemsDone, job.itemsTotal)]
                        .compactMap { $0 }.joined(separator: " · "))
                        .font(.caption2).foregroundStyle(.secondary)
                }
                Footer(entry: entry)
            }
        } else {
            Message(entry: entry)
        }
    }
}

struct LargeView: View {
    let entry: FitEntry
    var body: some View {
        if let job = entry.job {
            let others = entry.jobs.enumerated().filter { $0.offset != entry.focus }.prefix(3)
            VStack(alignment: .leading, spacing: 8) {
                Header(entry: entry)
                HStack(alignment: .firstTextBaseline) {
                    Text(job.name).font(.headline).lineLimit(1)
                    Spacer()
                    Text(Format.percent(job.progress) ?? "—").font(.title2).bold()
                }
                SegmentedBar(job: job)
                Text([Format.eta(job.etaSecs).map { "\($0) est" }, Format.items(job.itemsDone, job.itemsTotal),
                      Format.elapsed(job.elapsedSecs).map { "\($0) in" }].compactMap { $0 }.joined(separator: " · "))
                    .font(.caption2).foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 7) {
                    ForEach(Array(job.phases.enumerated()), id: \.offset) { _, p in
                        HStack(spacing: 8) {
                            Image(systemName: icon(p.state)).foregroundStyle(segmentColor(p.state, error: job.errorSeen))
                                .frame(width: 16)
                            Text(p.label).font(.subheadline)
                            Spacer()
                            Text(p.state == "pending" ? "next" : (Format.elapsed(p.elapsedSecs) ?? ""))
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                }
                if !others.isEmpty {
                    Divider()
                    ForEach(Array(others), id: \.offset) { _, j in
                        HStack(spacing: 8) {
                            Text(j.name).font(.caption).lineLimit(1).frame(width: 78, alignment: .leading)
                            SegmentedBar(job: j, height: 5)
                            Text(Format.eta(j.etaSecs) ?? (j.isRunning ? "" : "queued"))
                                .font(.caption2).foregroundStyle(.secondary).frame(width: 44, alignment: .trailing)
                        }
                    }
                }
                Spacer(minLength: 0)
                Footer(entry: entry)
            }
        } else {
            Message(entry: entry)
        }
    }

    private func icon(_ state: String) -> String {
        switch state {
        case "done": return "checkmark.circle.fill"
        case "running": return "play.circle.fill"
        case "failed": return "xmark.circle.fill"
        default: return "circle"
        }
    }
}
