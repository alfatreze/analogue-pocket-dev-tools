import Foundation

var failures = 0
func check(_ cond: Bool, _ msg: String, line: Int = #line) {
    if !cond { failures += 1; print("FAIL line \(line): \(msg)") }
}

let json = """
{"version":1,"updated_at":1000,"reachable":true,"error":null,"running":2,"queued":1,
 "jobs":[
  {"id":"fit-1","name":"alpha","state":"running","phase":"Fitter","progress":0.62,"eta_secs":840,
   "elapsed_secs":572,"items_done":3,"items_total":8,"error_seen":true,"waiting_on":null,
   "phases":[{"label":"Synthesis","state":"done","elapsed_secs":250},{"label":"Fitter","state":"running","elapsed_secs":322}]},
  {"id":"fit-3","name":"gamma","state":"queued","phase":null,"progress":null,"eta_secs":null,
   "elapsed_secs":null,"items_done":null,"items_total":null,"error_seen":false,"waiting_on":"fit-1","phases":[]}
 ]}
"""
let snap = SnapshotStore.decode(Data(json.utf8))
check(snap != nil, "decodes the app's snapshot")
check(snap?.jobs.count == 2 && snap?.running == 2 && snap?.queued == 1, "counts")
check(snap?.jobs[0].etaSecs == 840 && snap?.jobs[0].errorSeen == true, "snake_case keys map")
check(snap?.jobs[0].phases[1].elapsedSecs == 322, "nested keys map")
check(snap?.jobs[1].isRunning == false && snap?.jobs[1].waitingOn == "fit-1", "queued job")

check(SnapshotStore.decode(Data(json.replacingOccurrences(of: "\"version\":1", with: "\"version\":2").utf8)) == nil, "unknown version ignored")
check(SnapshotStore.decode(Data("not json".utf8)) == nil, "garbage ignored")
check(SnapshotStore.load(from: URL(fileURLWithPath: "/nonexistent/widget.json")) == nil, "missing file is nil")

check(Format.eta(30) == "<1m" && Format.eta(840) == "~14m" && Format.eta(3900) == "~1h 05m" && Format.eta(nil) == nil, "eta")
check(Format.elapsed(45) == "45s" && Format.elapsed(572) == "9m 32s" && Format.elapsed(3840) == "1h 04m", "elapsed")
check(Format.percent(0.625) == "63%" && Format.percent(nil) == nil, "percent rounds")
check(Format.items(3, 8) == "3/8 items" && Format.items(nil, 8) == nil && Format.items(0, 0) == nil, "items")

check(Rotation.focus(step: 0, count: 3) == 0 && Rotation.focus(step: 4, count: 3) == 1, "rotation wraps")
check(Rotation.focus(step: 5, count: 0) == 0, "rotation with no jobs")
check(Rotation.focus(step: -1, count: 3) == 2, "negative step wraps")

let fresh = FitSnapshot(version: 1, updatedAt: 1000, reachable: true, error: nil, running: 0, queued: 0, jobs: [])
check(!Staleness.isStale(fresh, now: Date(timeIntervalSince1970: 1100)), "fresh")
check(Staleness.isStale(fresh, now: Date(timeIntervalSince1970: 1000 + 301)), "stale after 5 min")
check(!Staleness.isStale(.empty, now: Date()), "never-written snapshot is not 'stale'")

print(failures == 0 ? "all model checks passed" : "\(failures) failure(s)")
exit(failures == 0 ? 0 : 1)
