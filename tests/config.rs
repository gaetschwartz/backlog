use backlog::config::Config;
use backlog::error::Error;
use backlog::vocab::{OutOfScope, TagDef, Vocabulary};

fn parse(text: &str) -> Result<Config, Error> {
    Config::parse(text, "config")
}

#[test]
fn a_missing_tags_key_means_free_tags() {
    let config = parse("schema = 2\n").expect("parses");
    assert_eq!(config.tags, None);
    assert_eq!(config.tags_required, 0);
    assert_eq!(config.out_of_scope, OutOfScope::Warn);
}

#[test]
fn the_list_form_is_closed_without_descriptions() {
    let config = parse("schema = 2\ntags = [\"bug\", \"perf\"]\n").expect("parses");
    assert_eq!(
        config.tags,
        Some(Vocabulary::from_names([
            "bug".to_owned(),
            "perf".to_owned()
        ]))
    );
}

#[test]
fn the_table_form_keeps_declaration_order_and_every_shape() {
    let text = "schema = 2\nout_of_scope = \"allow\"\n[tags]\nzeta = \"Last letter\"\nalpha = \"\"\n[tags.ingest]\ndescription = \"IMAP\"\nglobs = [\"crates/mail/**\"]\nout_of_scope = \"deny\"\n";
    let config = parse(text).expect("parses");
    let vocabulary = config.tags.as_ref().expect("closed");
    assert_eq!(vocabulary.names(), vec!["zeta", "alpha", "ingest"]);
    assert_eq!(
        vocabulary.get("zeta").map(|d| d.description.as_str()),
        Some("Last letter")
    );
    assert_eq!(
        vocabulary.get("ingest"),
        Some(&TagDef {
            description: "IMAP".to_owned(),
            globs: vec!["crates/mail/**".to_owned()],
            out_of_scope: Some(OutOfScope::Deny),
        })
    );
    assert_eq!(config.out_of_scope, OutOfScope::Allow);
    let rendered = config.render().expect("renders");
    assert_eq!(parse(&rendered).expect("round trips"), config);
}

#[test]
fn the_list_form_round_trips_as_a_list() {
    let config = parse("schema = 2\ntags_required = 1\ntags = [\"b\", \"a\"]\n").expect("parses");
    assert_eq!(
        config.render().expect("renders"),
        "schema = 2\ntags_required = 1\ntags = [\n    \"b\",\n    \"a\",\n]\n"
    );
}

#[test]
fn the_areas_key_means_a_closed_set_with_one_tag_required() {
    let config = parse("areas = [\"ingest\", \"ui\"]\nmin_version = \"0.0.1\"\n").expect("parses");
    assert_eq!(config.schema, 1);
    assert!(config.is_outdated());
    assert_eq!(config.tags_required, 1);
    assert_eq!(
        config.tags,
        Some(Vocabulary::from_names([
            "ingest".to_owned(),
            "ui".to_owned()
        ]))
    );
}

#[test]
fn invalid_vocabularies_are_reported() {
    for (text, needle) in [
        ("schema = 2\ntags = [\"\"]\n", "non-empty"),
        ("schema = 2\ntags = [\"Bad Name\"]\n", "invalid tag"),
        ("schema = 2\ntags = [\"a\", \"a\"]\n", "duplicate"),
        ("schema = 2\ntags = []\n", "at least one tag"),
        ("schema = 2\n[tags.a]\nglobs = [\"[\"]\n", "globs"),
        ("schema = 2\nareas = [\"a\"]\n", "only valid on schema 1"),
        ("schema = 3\n", "not supported"),
    ] {
        let Err(Error::ConfigInvalid { problems, .. }) = parse(text) else {
            panic!("{text:?} should be invalid");
        };
        assert!(
            problems.iter().any(|p| p.contains(needle)),
            "{text:?}: {problems:?}"
        );
    }
    assert!(matches!(
        parse("schema = 2\n[tags.a]\ndescription = 3\n"),
        Err(Error::ConfigParse { .. })
    ));
}
