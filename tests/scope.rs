use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const FILES: [&str; 6] = [
    "src/a.rs",
    "crates/mail/x.rs",
    "crates/mail/src/idle.rs",
    "ui/app.js",
    "docs/readme.md",
    "crates/web/y.rs",
];
const SCOPED: &str = "schema = 2\ntags_required = 1\nout_of_scope = \"warn\"\n[tags]\ndocs = \"\"\n[tags.ingest]\nglobs = [\"crates/mail/**\"]\n[tags.ui]\nglobs = [\"ui/**\"]\n";

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@e.x")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@e.x")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .current_dir(dir)
        .args(args)
        .env_remove("BACKLOG_PATH")
        .output()
        .expect("backlog runs")
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(dir: &Path, args: &[&str]) -> Output {
    let o = run(dir, args);
    assert!(
        o.status.success(),
        "backlog {args:?}: {}{}",
        out(&o),
        err(&o)
    );
    o
}

fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&out(&ok(dir, args))).expect("json")
}

fn fixture(config: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    for file in FILES {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, "one\ntwo\nthree\n").expect("write");
    }
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    set_config(dir.path(), config);
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn set_config(dir: &Path, config: &str) {
    std::fs::write(dir.join("backlog/.config.toml"), config).expect("config");
}

fn create(dir: &Path, extra: &[&str], locations: &[&str]) -> Output {
    let mut args = vec!["create"];
    args.extend_from_slice(extra);
    args.extend(["--priority", "2", "note"]);
    args.extend_from_slice(locations);
    run(dir, &args)
}

fn tags_of(dir: &Path, id: &str) -> serde_json::Value {
    json(dir, &["list", "-r", "--all"])
        .as_array()
        .expect("array")
        .iter()
        .find(|e| e["id"] == id)
        .expect("entry")["tags"]
        .clone()
}

fn policy(global: &str, tag: &str) -> String {
    format!(
        "schema = 2\ntags_required = 1\nout_of_scope = \"{global}\"\n[tags]\ndocs = \"\"\n[tags.ingest]\nglobs = [\"crates/mail/**\"]\n{tag}\n"
    )
}

#[test]
fn inference_is_the_union_over_every_location() {
    let dir = fixture(SCOPED);
    let o = ok(
        dir.path(),
        &[
            "create",
            "--priority",
            "2",
            "n",
            "crates/mail/src/idle.rs",
            "ui/app.js",
        ],
    );
    assert!(
        err(&o).contains("tags: ingest, ui (inferred: ingest, ui)"),
        "{}",
        err(&o)
    );
    let id = out(&o).trim().to_owned();
    assert_eq!(
        tags_of(dir.path(), &id),
        serde_json::json!(["ingest", "ui"])
    );
}

#[test]
fn explicit_tags_are_unioned_with_inferred_ones() {
    let dir = fixture(SCOPED);
    let o = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "docs",
            "--priority",
            "2",
            "n",
            "crates/mail/x.rs",
        ],
    );
    assert!(
        err(&o).contains("tags: docs, ingest (inferred: ingest)"),
        "{}",
        err(&o)
    );
    let id = out(&o).trim().to_owned();
    assert_eq!(
        tags_of(dir.path(), &id),
        serde_json::json!(["docs", "ingest"])
    );
}

#[test]
fn no_infer_keeps_only_the_explicit_tags() {
    let dir = fixture(SCOPED);
    let o = ok(
        dir.path(),
        &[
            "create",
            "--no-infer",
            "--tags",
            "docs",
            "--priority",
            "2",
            "n",
            "crates/mail/x.rs",
        ],
    );
    assert!(!err(&o).contains("inferred"));
    assert_eq!(
        tags_of(dir.path(), out(&o).trim()),
        serde_json::json!(["docs"])
    );
    let none = create(dir.path(), &["--no-infer"], &["crates/mail/x.rs"]);
    assert_eq!(none.status.code(), Some(1));
    assert!(
        err(&none).contains("at least 1 tag(s) required, got 0"),
        "{}",
        err(&none)
    );
}

#[test]
fn too_few_tags_lists_the_closed_vocabulary() {
    let dir = fixture(SCOPED);
    let o = create(dir.path(), &[], &["src/a.rs"]);
    assert_eq!(o.status.code(), Some(1));
    let text = err(&o);
    assert!(text.contains("at least 1 tag(s) required, got 0"), "{text}");
    assert!(text.contains("allowed tags: docs, ingest, ui"), "{text}");
}

#[test]
fn a_free_vocabulary_infers_nothing_and_reports_only_the_count() {
    let dir = fixture("schema = 2\ntags_required = 2\n");
    let o = create(dir.path(), &["--tags", "one"], &["crates/mail/x.rs"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("at least 2 tag(s) required, got 1"),
        "{}",
        err(&o)
    );
    assert!(!err(&o).contains("allowed tags:"));
    set_config(dir.path(), "schema = 2\n");
    let id = out(&ok(
        dir.path(),
        &["create", "--priority", "2", "n", "crates/mail/x.rs"],
    ));
    assert_eq!(tags_of(dir.path(), id.trim()), serde_json::json!([]));
}

#[test]
fn out_of_scope_allow_is_silent_on_create_and_edit() {
    let dir = fixture(&policy("allow", ""));
    let o = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "src/a.rs",
        ],
    );
    assert!(!err(&o).contains("warning"), "{}", err(&o));
    let id = out(&o).trim().to_owned();
    let edited = ok(dir.path(), &["edit", &id, "--tags", "ingest,docs"]);
    assert!(!err(&edited).contains("warning"));
}

#[test]
fn out_of_scope_warn_warns_on_stderr_and_still_writes() {
    let dir = fixture(&policy("warn", ""));
    let o = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "src/a.rs",
        ],
    );
    assert!(
        err(&o).contains("warning: tag \"ingest\" is out of scope"),
        "{}",
        err(&o)
    );
    let id = out(&o).trim().to_owned();
    let note_only = ok(dir.path(), &["edit", &id, "--note", "changed"]);
    assert!(
        !err(&note_only).contains("warning"),
        "note edits are not policed"
    );
    let tags = ok(dir.path(), &["edit", &id, "--tags", "ingest"]);
    assert!(err(&tags).contains("out of scope"));
    let inside = ok(dir.path(), &["edit", &id, "crates/mail/x.rs"]);
    assert!(!err(&inside).contains("warning"), "{}", err(&inside));
    let moved = ok(dir.path(), &["edit", &id, "src/a.rs"]);
    assert!(err(&moved).contains("out of scope"), "{}", err(&moved));
}

#[test]
fn out_of_scope_deny_refuses_and_names_the_tag_globs_and_locations() {
    let dir = fixture(&policy("deny", ""));
    let o = create(
        dir.path(),
        &["--tags", "ingest"],
        &["src/a.rs", "ui/app.js"],
    );
    assert_eq!(o.status.code(), Some(1));
    let text = err(&o);
    assert!(text.contains("\"ingest\""), "{text}");
    assert!(text.contains("crates/mail/**"), "{text}");
    assert!(
        text.contains("src/a.rs") && text.contains("ui/app.js"),
        "{text}"
    );
    assert_eq!(
        json(dir.path(), &["list", "-r", "--all"]),
        serde_json::json!([])
    );
    let id = out(&ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "crates/mail/x.rs",
        ],
    ));
    let id = id.trim();
    let tags = run(
        dir.path(),
        &["edit", id, "--tags", "docs,ingest", "src/a.rs"],
    );
    assert_eq!(tags.status.code(), Some(1));
    assert!(err(&tags).contains("out of scope"));
    assert_eq!(tags_of(dir.path(), id), serde_json::json!(["ingest"]));
    ok(dir.path(), &["edit", id, "--tags", "docs", "src/a.rs"]);
}

#[test]
fn a_per_tag_policy_overrides_the_global_default() {
    let dir = fixture(&policy("allow", "out_of_scope = \"deny\""));
    let o = create(dir.path(), &["--tags", "ingest"], &["src/a.rs"]);
    assert_eq!(o.status.code(), Some(1));
    let dir = fixture(&policy("deny", "out_of_scope = \"allow\""));
    let o = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "src/a.rs",
        ],
    );
    assert!(!err(&o).contains("warning"));
}

#[test]
fn check_only_warns_about_out_of_scope_tags() {
    let dir = fixture(&policy("allow", ""));
    ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "src/a.rs",
        ],
    );
    let quiet = ok(dir.path(), &["check"]);
    assert!(!out(&quiet).contains("out of scope"), "{}", out(&quiet));
    for level in ["warn", "deny"] {
        set_config(dir.path(), &policy(level, ""));
        let checked = run(dir.path(), &["check"]);
        assert_eq!(checked.status.code(), Some(0), "{}", out(&checked));
        assert!(out(&checked).contains("warning: "), "{}", out(&checked));
        assert!(out(&checked).contains("out of scope"), "{}", out(&checked));
        assert!(
            out(&checked).contains("0 errors, 1 warnings"),
            "{}",
            out(&checked)
        );
    }
    set_config(dir.path(), &policy("deny", "out_of_scope = \"allow\""));
    assert!(!out(&ok(dir.path(), &["check"])).contains("out of scope"));
}

#[test]
fn a_directory_location_matches_a_directory_glob() {
    let dir = fixture(SCOPED);
    for spec in ["crates/mail", "crates/mail/"] {
        let found = json(dir.path(), &["tags", "--of", spec, "-r"]);
        assert_eq!(found["tags"], serde_json::json!(["ingest"]), "{spec}");
    }
    let o = ok(
        dir.path(),
        &["create", "--priority", "2", "n", "crates/mail"],
    );
    assert!(err(&o).contains("inferred: ingest"), "{}", err(&o));
    let line_range = json(dir.path(), &["tags", "--of", "crates/mail:1", "-r"]);
    assert_eq!(line_range["tags"], serde_json::json!([]));
}

#[test]
fn star_stays_in_a_directory_and_double_star_crosses() {
    let dir = fixture(
        "schema = 2\n[tags.shallow]\nglobs = [\"crates/mail/*\"]\n[tags.deep]\nglobs = [\"crates/mail/**\"]\n",
    );
    let found = json(
        dir.path(),
        &[
            "tags",
            "--of",
            "crates/mail/x.rs",
            "crates/mail/src/idle.rs",
            "-r",
        ],
    );
    assert_eq!(
        found["paths"][0]["tags"],
        serde_json::json!(["shallow", "deep"])
    );
    assert_eq!(found["paths"][1]["tags"], serde_json::json!(["deep"]));
}

#[test]
fn list_and_search_filter_by_glob() {
    let dir = fixture("schema = 2\n");
    let mail = out(&ok(
        dir.path(),
        &[
            "create",
            "--priority",
            "2",
            "mail",
            "crates/mail/src/idle.rs",
        ],
    ));
    let ui = out(&ok(
        dir.path(),
        &["create", "--priority", "2", "ui", "ui/app.js"],
    ));
    let src = out(&ok(
        dir.path(),
        &["create", "--priority", "2", "src", "src/a.rs"],
    ));
    let ids = |args: &[&str]| -> Vec<String> {
        let mut found: Vec<String> = json(dir.path(), args)
            .as_array()
            .expect("array")
            .iter()
            .map(|e| e["id"].as_str().expect("id").to_owned())
            .collect();
        found.sort();
        found
    };
    let sorted = |ids: &[&str]| {
        let mut v: Vec<String> = ids.iter().map(|s| s.trim().to_owned()).collect();
        v.sort();
        v
    };
    assert_eq!(
        ids(&["list", "-r", "--glob", "crates/**"]),
        sorted(&[&mail])
    );
    assert_eq!(
        ids(&["list", "-r", "--glob", "crates/*"]),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(&["list", "-r", "--glob", "crates/**,ui/**"]),
        sorted(&[&mail, &ui])
    );
    assert_eq!(
        ids(&["list", "-r", "--glob", "ui/**", "--glob", "src/*.rs"]),
        sorted(&[&ui, &src])
    );
    assert_eq!(
        ids(&["search", "note", "-r", "--glob", "ui/**"]),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(&["search", "ui", "-r", "--glob", "ui/**"]),
        sorted(&[&ui])
    );
    assert_eq!(
        ids(&["list", "-r", "--glob", "**/*.rs", "--priority", "2"]),
        sorted(&[&mail, &src])
    );
    assert_eq!(
        ids(&["list", "-r", "--glob", "**/*.rs", "--path", "idle"]),
        sorted(&[&mail])
    );
    let bad = run(dir.path(), &["list", "--glob", "[oops"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(err(&bad).contains("--glob"), "{}", err(&bad));
}

#[test]
fn tags_of_prints_text_and_json() {
    let dir = fixture(SCOPED);
    let text = out(&ok(
        dir.path(),
        &["tags", "--of", "crates/mail/x.rs", "ui/app.js", "src/a.rs"],
    ));
    assert_eq!(
        text,
        "crates/mail/x.rs  ingest\nui/app.js  ui\nsrc/a.rs  -\ninferred: ingest, ui\n"
    );
    let raw = json(
        dir.path(),
        &["tags", "--of", "crates/mail/x.rs", "src/a.rs", "-r"],
    );
    assert_eq!(raw["tags"], serde_json::json!(["ingest"]));
    assert_eq!(raw["paths"][0]["path"], "crates/mail/x.rs");
    assert_eq!(raw["paths"][1]["tags"], serde_json::json!([]));
}

#[test]
fn editing_a_glob_never_turns_a_sealed_entry_into_an_error() {
    let dir = fixture(&policy("deny", ""));
    ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "crates/mail/x.rs",
        ],
    );
    set_config(
        dir.path(),
        &policy("deny", "").replace("crates/mail/**", "elsewhere/**"),
    );
    let checked = run(dir.path(), &["check"]);
    assert_eq!(checked.status.code(), Some(0), "{}", out(&checked));
    assert!(
        out(&checked).contains("0 errors, 1 warnings"),
        "{}",
        out(&checked)
    );
}
