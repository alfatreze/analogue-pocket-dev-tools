import Foundation

struct FitPhase: Codable, Equatable {
    var label: String
    var state: String
    var elapsedSecs: UInt64?
}

struct FitJob: Codable, Equatable {
    var id: String
    var name: String
    var state: String
    var phase: String?
    var progress: Double?
    var etaSecs: UInt64?
    var elapsedSecs: UInt64?
    var itemsDone: UInt32?
    var itemsTotal: UInt32?
    var errorSeen: Bool
    var waitingOn: String?
    var phases: [FitPhase]

    var isRunning: Bool { state == "running" }
}

struct FitSnapshot: Codable, Equatable {
    var version: UInt32
    var updatedAt: Int64
    var reachable: Bool
    var error: String?
    var running: UInt32
    var queued: UInt32
    var jobs: [FitJob]

    static let supportedVersion: UInt32 = 1
    static let empty = FitSnapshot(version: supportedVersion, updatedAt: 0, reachable: true, error: nil, running: 0, queued: 0, jobs: [])
}

enum SnapshotStore {
    static let appId = "com.alfatreze.analogue-pocket-dev-tools"

    /// The sandbox hides the real home from `NSHomeDirectory()`, so ask the user database.
    static func realHome() -> String {
        if let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir {
            return String(cString: dir)
        }
        return NSHomeDirectory()
    }

    static func defaultURL() -> URL {
        URL(fileURLWithPath: realHome())
            .appendingPathComponent("Library/Application Support/\(appId)/widget-snapshot.json")
    }

    static func decode(_ data: Data) -> FitSnapshot? {
        let dec = JSONDecoder()
        dec.keyDecodingStrategy = .convertFromSnakeCase
        guard let snap = try? dec.decode(FitSnapshot.self, from: data), snap.version == FitSnapshot.supportedVersion else {
            return nil
        }
        return snap
    }

    /// nil when the file is missing or unreadable (the app has not enabled the widget yet).
    static func load(from url: URL = defaultURL()) -> FitSnapshot? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return decode(data)
    }
}

enum Format {
    /// `~14m`, `~1h 05m`, `<1m`.
    static func eta(_ secs: UInt64?) -> String? {
        guard let s = secs else { return nil }
        if s < 60 { return "<1m" }
        let m = s / 60
        if m < 60 { return "~\(m)m" }
        return String(format: "~%dh %02dm", m / 60, m % 60)
    }

    /// `9m 32s`, `1h 04m`, `45s`.
    static func elapsed(_ secs: UInt64?) -> String? {
        guard let s = secs else { return nil }
        if s < 60 { return "\(s)s" }
        if s < 3600 { return "\(s / 60)m \(s % 60)s" }
        return String(format: "%dh %02dm", s / 3600, (s % 3600) / 60)
    }

    static func percent(_ p: Double?) -> String? {
        guard let p = p else { return nil }
        return "\(Int((p * 100).rounded()))%"
    }

    static func items(_ done: UInt32?, _ total: UInt32?) -> String? {
        guard let d = done, let t = total, t > 0 else { return nil }
        return "\(d)/\(t) items"
    }
}

enum Rotation {
    /// Seconds each fit stays on screen before the widget shows the next one.
    static let secondsPerFit: TimeInterval = 15
    /// How many rotation steps one timeline covers.
    static let steps = 40

    /// Index of the fit to show at step `step` (0-based) among `count` fits.
    static func focus(step: Int, count: Int) -> Int {
        count <= 0 ? 0 : ((step % count) + count) % count
    }
}

enum Staleness {
    /// A snapshot older than this is shown as out of date.
    static let staleAfter: TimeInterval = 5 * 60

    static func isStale(_ snap: FitSnapshot, now: Date) -> Bool {
        snap.updatedAt > 0 && now.timeIntervalSince1970 - TimeInterval(snap.updatedAt) > staleAfter
    }
}
