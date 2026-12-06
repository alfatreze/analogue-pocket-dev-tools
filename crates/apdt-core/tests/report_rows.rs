use apdt_core::taud::TaudReport;
use serde_json::json;

fn report() -> TaudReport {
    serde_json::from_value(json!({
        "format": 1,
        "profile": "tau",
        "verdict": "no result",
        "tests": [
            { "id": 1, "name": "CT_SDRAM", "result": "pass", "value": 7 },
            { "id": 2, "name": "CT_MP3", "result": "fail", "value": 0 }
        ],
        "entries": {
            "info_rows": [
                { "row": 0, "label": "MP frames", "value": "1200" },
                { "row": 1, "label": "mp3 queue", "value": "3" },
                { "row": 2, "label": "Heap free", "value": "42 KB" }
            ],
            "track_info": [
                { "which": "cur", "field": 0, "label": "Title", "value": "Song MP" }
            ]
        },
        "unknown": []
    }))
    .unwrap()
}

#[test]
fn grep_keeps_matching_rows_case_insensitively_and_counts_them() {
    let mut r = report();
    let (kept, total) = r.filter_rows("MP ");
    assert_eq!(total, 6);
    // "MP frames", "mp3 queue" does not contain "mp " ... only the label "MP frames"; "Song MP" has no trailing text.
    assert_eq!(kept, 1);
    assert_eq!(r.entries.info_rows.len(), 1);
    assert_eq!(r.entries.info_rows[0].label, "MP frames");
    assert!(r.tests.is_empty() && r.entries.track_info.is_empty());

    let mut r = report();
    let (kept, _) = r.filter_rows("mp");
    // CT_MP3, MP frames, mp3 queue, Song MP
    assert_eq!(kept, 4);
    assert_eq!(r.tests.len(), 1);
    assert_eq!(r.entries.track_info.len(), 1);
}

#[test]
fn grep_matches_values_too() {
    let mut r = report();
    assert_eq!(r.filter_rows("42 kb").0, 1);
    assert_eq!(r.entries.info_rows[0].label, "Heap free");
}

#[test]
fn rows_table_lists_every_section_and_says_when_empty() {
    let t = report().rows_table();
    for needle in [
        "Tests",
        "CT_SDRAM",
        "Info rows",
        "Heap free",
        "42 KB",
        "Track info",
        "Song MP",
    ] {
        assert!(t.contains(needle), "{needle} in\n{t}");
    }
    let mut r = report();
    r.filter_rows("zzz-no-match");
    assert_eq!(r.rows_table(), "no rows");
}
