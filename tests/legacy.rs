#![cfg(feature = "legacy-migrate")]

use std::fs;

use backlog::entry::Validation;
use backlog::migrate::legacy::{convert_entry, parse_config};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy");

fn read(name: &str) -> String {
    fs::read_to_string(format!("{FIXTURES}/{name}")).expect("fixture is readable")
}

fn areas() -> Vec<String> {
    parse_config(&read(".config.nuon"))
        .expect("fixture config parses")
        .areas
}

#[test]
fn nushell_sealed_entries_convert_and_validate() {
    let areas = areas();
    for (stem, locations) in [("a1b2c3", 2), ("d4e5f6", 1), ("legacy-1", 0)] {
        let entry = convert_entry(stem, &read(&format!("{stem}.nuon")), &areas).expect("converts");
        assert_eq!(entry.locations.len(), locations);
        let ids = [entry.id.clone()];
        let options = Validation {
            areas: Some(&areas),
            ids: None,
            ignore_seal: false,
        };
        assert!(
            entry.validate(&options).is_empty(),
            "{stem}: {:?}",
            entry.validate(&options)
        );
        drop(ids);
    }
}

#[test]
fn fractional_seconds_and_offsets_survive_conversion() {
    let entry = convert_entry("d4e5f6", &read("d4e5f6.nuon"), &areas()).expect("converts");
    assert_eq!(entry.added.to_string(), "2026-10-09T07:30:15.25Z");
    assert_eq!(entry.blocked_by.len(), 1);
}

#[test]
fn a_hand_edited_legacy_entry_is_refused() {
    let tampered = read("a1b2c3.nuon").replace("second line", "second LINE");
    let problems =
        convert_entry("a1b2c3", &tampered, &areas()).expect_err("seal no longer matches");
    assert!(
        problems.iter().any(|p| p.starts_with("seal:")),
        "{problems:?}"
    );
}

#[test]
fn an_entry_outside_the_configured_areas_is_refused() {
    let problems = convert_entry("a1b2c3", &read("a1b2c3.nuon"), &["other".to_owned()])
        .expect_err("area unknown");
    assert!(problems.iter().any(|p| p.contains("area")), "{problems:?}");
}

#[test]
fn a_file_name_that_differs_from_the_id_is_refused() {
    let problems = convert_entry("zzzzzz", &read("a1b2c3.nuon"), &areas()).expect_err("id differs");
    assert!(
        problems.iter().any(|p| p.contains("file name")),
        "{problems:?}"
    );
}
