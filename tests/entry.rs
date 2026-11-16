use backlog::entry::{CommitSha, EntryId, IdSet, Location};
use backlog::query::{DEFAULT_SORT, SortField, parse_priorities, parse_sort, resolve_time};
use backlog::schema::v1::EntryV1;
use backlog::schema::{Entry, LATEST, Resolution, Validation};
use backlog::store::{parse_entry, render_entry};
use backlog::vocab::Vocabulary;
use jiff::Timestamp;

fn sample() -> Entry {
    Entry {
        schema: LATEST,
        id: EntryId::new("a1b2c3"),
        added: "2026-10-08T08:00:00Z".parse().expect("timestamp"),
        added_at_commit: CommitSha::new("0123456789abcdef0123456789abcdef01234567"),
        tags: vec!["ingest".to_owned(), "perf".to_owned()],
        priority: 2,
        note: "a note\nwith two lines and a \"quote\" \u{2014} \u{e9}".to_owned(),
        blocked_by: vec![EntryId::new("d4e5f6")],
        seal: String::new(),
        locations: vec![
            Location {
                path: "src/a.rs".to_owned(),
                start: Some(1),
                end: Some(3),
            },
            Location {
                path: "README.md".to_owned(),
                start: None,
                end: None,
            },
        ],
        resolution: None,
    }
    .sealed()
}

fn plain() -> Validation<'static> {
    Validation {
        vocabulary: None,
        tags_required: 0,
        ids: None,
        ignore_seal: false,
    }
}

#[test]
fn the_seal_pins_the_canonical_form() {
    assert_eq!(
        sample().seal,
        "e5dd5d5795bc326e9bb47bb6141680818e4605a326aebc2b2cc53da3c6fee5a3"
    );
}

#[test]
fn the_frozen_v1_seal_keeps_its_original_formula() {
    let old = EntryV1 {
        schema: 1,
        id: EntryId::new("a1b2c3"),
        added: "2026-10-08T08:00:00Z".parse().expect("timestamp"),
        added_at_commit: CommitSha::new("0123456789abcdef0123456789abcdef01234567"),
        area: "ingest".to_owned(),
        priority: 2,
        note: "a note\nwith two lines and a \"quote\" \u{2014} \u{e9}".to_owned(),
        blocked_by: vec![EntryId::new("d4e5f6")],
        seal: String::new(),
        locations: sample().locations,
    };
    assert_eq!(
        old.compute_seal(),
        "2c4b7f9ff875051935ca9d7e7667be62df73808739a3160d3aa347b3669ec555"
    );
}

#[test]
fn a_resolved_entry_seals_the_resolution_and_round_trips() {
    let mut entry = sample();
    entry.resolution = Some(Resolution {
        resolved: "2026-10-09T08:00:00Z".parse().expect("timestamp"),
        resolved_at_commit: CommitSha::new("fedcba9876543210fedcba9876543210fedcba98"),
        note: Some("done".to_owned()),
    });
    let entry = entry.sealed();
    assert_eq!(
        entry.seal,
        "9bc25555333b00cd6b476f0dfc9e6c207d85d8cb1543132520bbcfde11a219a7"
    );
    let text = render_entry(&entry).expect("renders");
    assert_eq!(parse_entry(&text).expect("parses"), entry);
    let open = render_entry(&sample()).expect("renders");
    assert!(open.contains("status = \"open\"") && !open.contains("resolved"));
}

#[test]
fn toml_round_trip_keeps_the_entry_and_its_seal() {
    let entry = sample();
    let text = render_entry(&entry).expect("renders");
    let parsed = parse_entry(&text).expect("parses");
    assert_eq!(parsed, entry);
    assert!(parsed.validate(&plain()).is_empty());
}

#[test]
fn reformatting_the_file_keeps_the_seal_valid_and_a_value_change_breaks_it() {
    let text = render_entry(&sample()).expect("renders");
    let reordered: String = {
        let mut lines: Vec<&str> = text.lines().collect();
        lines.swap(1, 2);
        lines.join("\n")
    };
    assert!(parse_entry(&reordered).expect("parses").seal_valid());
    let edited = text.replace("perf", "ui");
    assert!(!parse_entry(&edited).expect("parses").seal_valid());
}

#[test]
fn validation_reports_each_defect() {
    let mut entry = sample();
    entry.priority = 9;
    entry.note = "  ".to_owned();
    entry.blocked_by = vec![EntryId::new("a1b2c3"), EntryId::new("zzzzzz")];
    entry.locations = vec![Location {
        path: String::new(),
        start: Some(5),
        end: Some(2),
    }];
    let known: IdSet = [EntryId::new("a1b2c3")].into_iter().collect();
    let vocabulary = Vocabulary::from_names(["ui".to_owned()]);
    let problems = entry.clone().sealed().validate(&Validation {
        vocabulary: Some(&vocabulary),
        tags_required: 3,
        ids: Some(&known),
        ignore_seal: false,
    });
    for needle in [
        "tags: ingest is not in the configured tags",
        "tags: at least 3 required",
        "priority:",
        "note:",
        "cannot block itself",
        "unknown id zzzzzz",
        "path must be",
        "start must be <= end",
    ] {
        assert!(
            problems.iter().any(|p| p.contains(needle)),
            "{needle} in {problems:?}"
        );
    }
}

#[test]
fn location_specs_split_on_the_last_numeric_tail() {
    assert_eq!(
        Location::parse("a/b.rs:12-30"),
        Location {
            path: "a/b.rs".to_owned(),
            start: Some(12),
            end: Some(30)
        }
    );
    assert_eq!(Location::parse("a/b.rs:7").display(), "a/b.rs:7");
    assert_eq!(Location::parse("docs/a:b.md").path, "docs/a:b.md");
    assert_eq!(Location::parse("x:1-").path, "x:1-");
}

#[test]
fn sort_specs_and_priorities_parse() {
    assert_eq!(parse_sort("").expect("default"), DEFAULT_SORT.to_vec());
    let specs = parse_sort("-added,id").expect("parses");
    assert!(
        specs[0].descending
            && specs[0].field == SortField::Added
            && specs[1].field == SortField::Id
    );
    assert!(parse_sort("colour").is_err());
    assert_eq!(parse_priorities("1, 3").expect("parses"), vec![1, 3]);
    assert!(parse_priorities("9").is_err());
}

#[test]
fn durations_dates_and_bare_until_dates_resolve() {
    let now: Timestamp = "2026-10-08T12:00:00Z".parse().expect("timestamp");
    assert_eq!(
        resolve_time("7day", now, false)
            .expect("duration")
            .to_string(),
        "2026-10-01T12:00:00Z"
    );
    assert_eq!(
        resolve_time("2wk", now, false)
            .expect("duration")
            .to_string(),
        "2026-09-24T12:00:00Z"
    );
    assert_eq!(
        resolve_time("2026-10-05T12:00:00+02:00", now, true)
            .expect("date")
            .to_string(),
        "2026-10-05T10:00:00Z"
    );
    assert!(resolve_time("yesterday-ish", now, false).is_err());
    let start = resolve_time("2026-10-05", now, false).expect("bare since");
    let end = resolve_time("2026-10-05", now, true).expect("bare until");
    assert!(end > start && end.as_second() - start.as_second() >= 23 * 3600);
}
