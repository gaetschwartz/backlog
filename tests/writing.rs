use std::path::Path;
use std::process::{Command, Output};

use backlog::entry::Location;
use backlog::error::SEAL_GUIDANCE;
use backlog::store::parse_entry;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const UNCOMMITTED: &str =
    "these lines are uncommitted; commit first, cite the bare path, or cite unchanged lines";
const NOT_COMMITTED: &str = "is not committed yet; commit it first (a defect in code you are writing now is fixed, not recorded)";
const TAG_CHARS: &str =
    "use lowercase letters, digits, `_` and `-`, starting with a letter or digit";

fn git(dir: &Path, args: &[&str]) -> String {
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
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .current_dir(dir)
        .args(args)
        .env_remove("BACKLOG_PATH")
        .output()
        .expect("backlog runs")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "backlog {args:?}: {}{}",
        stdout(&out),
        stderr(&out)
    );
    stdout(&out)
}

const BIG: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";

fn repo_with(config: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    std::fs::write(dir.path().join("src/a.rs"), "one\ntwo\nthree\n").expect("write");
    std::fs::write(dir.path().join("src/big.rs"), BIG).expect("write");
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(dir.path().join("backlog/.config.toml"), config).expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn repo() -> TempDir {
    repo_with("schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n")
}

fn make(dir: &Path, extra: &[&str], note: &str, locations: &[&str]) -> Output {
    let mut args = vec!["create", "--tags", "ingest", "--priority", "2"];
    args.extend_from_slice(extra);
    args.push(note);
    args.extend_from_slice(locations);
    run(dir, &args)
}

fn line(id: &str, note: &str) -> String {
    format!("`{id}` (P2) {note}")
}

fn recorded(out: &Output, note: &str) -> String {
    format!("recorded {}\n", line(stdout(out).trim(), note))
}

fn create(dir: &Path, note: &str, locations: &[&str]) -> String {
    let out = make(dir, &[], note, locations);
    assert!(out.status.success(), "{}", stderr(&out));
    stdout(&out).trim().to_owned()
}

fn locations_of(dir: &Path, id: &str) -> Vec<Location> {
    let text = std::fs::read_to_string(dir.join(format!("backlog/{id}.toml"))).expect("read");
    parse_entry(&text).expect("parse").locations
}

fn at(path: &str, start: u64, end: Option<u64>) -> Location {
    Location {
        path: path.to_owned(),
        start: Some(start),
        end,
    }
}

fn whole(path: &str) -> Location {
    Location {
        path: path.to_owned(),
        start: None,
        end: None,
    }
}

fn entry_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("backlog"))
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".toml") && n != ".config.toml")
        .collect();
    names.sort();
    names
}

fn pin_refs(dir: &Path) -> String {
    git(
        dir,
        &["for-each-ref", "--format=%(refname)", "refs/backlog/"],
    )
}

fn uncommitted(location: &str) -> String {
    format!("error: cannot create the entry\n  help: {location}: {UNCOMMITTED}\n")
}

#[test]
fn a_range_below_inserted_lines_maps_to_head() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), format!("new1\nnew2\n{BIG}")).expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:5-6"]);
    assert_eq!(
        stderr(&out),
        format!(
            "location: src/big.rs:5-6 (lines 3-4 at HEAD)\n{}",
            recorded(&out, "n")
        )
    );
    let id = stdout(&out).trim().to_owned();
    assert_eq!(
        locations_of(dir.path(), &id),
        vec![at("src/big.rs", 3, Some(4))]
    );
}

#[test]
fn a_single_line_maps_to_head_and_says_so() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), format!("new1\n{BIG}")).expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:4"]);
    assert_eq!(
        stderr(&out),
        format!(
            "location: src/big.rs:4 (line 3 at HEAD)\n{}",
            recorded(&out, "n")
        )
    );
    let id = stdout(&out).trim().to_owned();
    assert_eq!(
        locations_of(dir.path(), &id),
        vec![at("src/big.rs", 3, None)]
    );
}

#[test]
fn a_range_above_the_changes_is_stored_as_cited_without_a_note() {
    let dir = repo();
    std::fs::write(
        dir.path().join("src/big.rs"),
        BIG.replace("l8\n", "changed\n"),
    )
    .expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:2-3"]);
    assert_eq!(stderr(&out), recorded(&out, "n"));
    let id = stdout(&out).trim().to_owned();
    assert_eq!(
        locations_of(dir.path(), &id),
        vec![at("src/big.rs", 2, Some(3))]
    );
}

#[test]
fn a_range_after_a_deletion_shifts_down_to_head() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), BIG.replace("l2\nl3\n", "")).expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:3-4"]);
    assert_eq!(
        stderr(&out),
        format!(
            "location: src/big.rs:3-4 (lines 5-6 at HEAD)\n{}",
            recorded(&out, "n")
        )
    );
    let id = stdout(&out).trim().to_owned();
    assert_eq!(
        locations_of(dir.path(), &id),
        vec![at("src/big.rs", 5, Some(6))]
    );
}

#[test]
fn a_range_touching_modified_lines_is_refused() {
    let dir = repo();
    std::fs::write(
        dir.path().join("src/big.rs"),
        BIG.replace("l5\n", "changed\n"),
    )
    .expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:4-5"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr(&out), uncommitted("src/big.rs:4-5"));
    assert_eq!(entry_files(dir.path()), Vec::<String>::new());
}

#[test]
fn a_range_touching_added_lines_is_refused() {
    let dir = repo();
    std::fs::write(
        dir.path().join("src/big.rs"),
        BIG.replace("l5\n", "l5\nadded\n"),
    )
    .expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:5-7"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr(&out), uncommitted("src/big.rs:5-7"));
}

#[test]
fn a_range_spanning_a_deletion_is_refused() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), BIG.replace("l5\nl6\n", "")).expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:4-5"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr(&out), uncommitted("src/big.rs:4-5"));
}

#[test]
fn a_range_past_the_working_tree_end_is_refused_with_the_length() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), BIG.replace("l9\nl10\n", "")).expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs:7-9"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: cannot create the entry\n  help: src/big.rs:7-9: the file has only 8 lines in the working tree\n"
    );
}

#[test]
fn a_bare_path_on_a_dirty_file_is_accepted_unchanged() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), format!("new\n{BIG}")).expect("write");
    let out = make(dir.path(), &[], "n", &["src/big.rs"]);
    assert_eq!(stderr(&out), recorded(&out, "n"));
    let id = stdout(&out).trim().to_owned();
    assert_eq!(locations_of(dir.path(), &id), vec![whole("src/big.rs")]);
}

#[test]
fn staged_changes_map_like_working_tree_ones() {
    let dir = repo();
    std::fs::write(dir.path().join("src/big.rs"), format!("new\n{BIG}")).expect("write");
    git(dir.path(), &["add", "src/big.rs"]);
    let out = make(dir.path(), &[], "n", &["src/big.rs:2"]);
    assert_eq!(
        stderr(&out),
        format!(
            "location: src/big.rs:2 (line 1 at HEAD)\n{}",
            recorded(&out, "n")
        )
    );
}

#[test]
fn an_untracked_file_is_refused_with_or_without_lines() {
    let dir = repo();
    std::fs::write(dir.path().join("newfile.rs"), "a\nb\n").expect("write");
    for spec in ["newfile.rs:1", "newfile.rs"] {
        let out = make(dir.path(), &[], "n", &[spec]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            stderr(&out),
            format!(
                "error: cannot create the entry\n  help: {} {NOT_COMMITTED}\n",
                spec.split(':').next().expect("path")
            )
        );
    }
    assert_eq!(entry_files(dir.path()), Vec::<String>::new());
}

#[test]
fn a_staged_new_file_is_not_committed_either() {
    let dir = repo();
    std::fs::write(dir.path().join("added.rs"), "a\n").expect("write");
    git(dir.path(), &["add", "added.rs"]);
    let out = make(dir.path(), &[], "n", &["added.rs:1"]);
    assert_eq!(
        stderr(&out),
        format!("error: cannot create the entry\n  help: added.rs {NOT_COMMITTED}\n")
    );
}

#[test]
fn a_file_deleted_in_the_working_tree_keeps_its_bare_path_and_refuses_lines() {
    let dir = repo();
    std::fs::remove_file(dir.path().join("src/big.rs")).expect("remove");
    let out = make(dir.path(), &[], "n", &["src/big.rs:2"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr(&out), uncommitted("src/big.rs:2"));
    let out = make(dir.path(), &[], "n", &["src/big.rs"]);
    assert_eq!(stderr(&out), recorded(&out, "n"));
    assert!(out.status.success());
}

#[test]
fn edit_maps_dirty_locations_and_reports_them() {
    let dir = repo();
    let id = create(dir.path(), "n", &["src/a.rs:1"]);
    std::fs::write(dir.path().join("src/big.rs"), format!("new1\nnew2\n{BIG}")).expect("write");
    let out = run(dir.path(), &["edit", &id, "src/big.rs:5-6"]);
    assert_eq!(stdout(&out), format!("edited {}\n", line(&id, "n")));
    assert_eq!(
        stderr(&out),
        "location: src/big.rs:5-6 (lines 3-4 at HEAD)\n"
    );
    assert_eq!(
        locations_of(dir.path(), &id),
        vec![at("src/big.rs", 3, Some(4))]
    );
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn edit_refuses_modified_and_untracked_locations() {
    let dir = repo();
    let id = create(dir.path(), "n", &["src/a.rs:1"]);
    std::fs::write(
        dir.path().join("src/big.rs"),
        BIG.replace("l5\n", "changed\n"),
    )
    .expect("write");
    std::fs::write(dir.path().join("newfile.rs"), "a\n").expect("write");
    let out = run(dir.path(), &["edit", &id, "src/big.rs:5"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!("error: cannot edit the entry\n  help: src/big.rs:5: {UNCOMMITTED}\n")
    );
    let out = run(dir.path(), &["edit", &id, "newfile.rs"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!("error: cannot edit the entry\n  help: newfile.rs {NOT_COMMITTED}\n")
    );
    assert_eq!(locations_of(dir.path(), &id), vec![at("src/a.rs", 1, None)]);
}

#[test]
fn an_identical_create_is_refused_naming_the_existing_entry() {
    let dir = repo();
    let id = create(dir.path(), "same", &["src/a.rs:1-2", "src/big.rs"]);
    let out = run(
        dir.path(),
        &[
            "create",
            "--tags",
            "ui",
            "--priority",
            "4",
            "  same\n",
            "src/big.rs",
            "src/a.rs:1-2",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        stderr(&out),
        format!(
            "error: already recorded as {id} (P2); nothing created\n  help: pass --allow-duplicate to create it anyway\n"
        )
    );
    assert_eq!(entry_files(dir.path()), vec![format!("{id}.toml")]);
}

#[test]
fn the_duplicate_check_ignores_resolved_entries_and_other_locations() {
    let dir = repo();
    let id = create(dir.path(), "same", &["src/a.rs:1-2"]);
    create(dir.path(), "same", &["src/a.rs:1-3"]);
    ok(dir.path(), &["resolve", &id]);
    let again = create(dir.path(), "same", &["src/a.rs:1-2"]);
    assert_eq!(entry_files(dir.path()).len(), 3);
    assert_ne!(again, id);
}

#[test]
fn allow_duplicate_creates_the_second_entry() {
    let dir = repo();
    let first = create(dir.path(), "same", &["src/a.rs:1-2"]);
    let out = make(
        dir.path(),
        &["--allow-duplicate"],
        "same",
        &["src/a.rs:1-2"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let second = stdout(&out).trim().to_owned();
    assert_ne!(first, second);
    assert_eq!(
        stderr(&out),
        format!(
            "note: open entries already cite src/a.rs:1-2: {first} (P2) same\n{}",
            recorded(&out, "same")
        )
    );
}

#[test]
fn a_dirty_file_duplicate_is_detected_on_head_line_numbers() {
    let dir = repo();
    let id = create(dir.path(), "same", &["src/big.rs:3-4"]);
    std::fs::write(dir.path().join("src/big.rs"), format!("new1\nnew2\n{BIG}")).expect("write");
    let out = make(dir.path(), &[], "same", &["src/big.rs:5-6"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "error: already recorded as {id} (P2); nothing created\n  help: pass --allow-duplicate to create it anyway\n"
        )
    );
}

#[test]
fn an_overlapping_open_entry_with_another_note_is_reported() {
    let dir = repo();
    let first = create(dir.path(), "first note", &["src/a.rs:1-2"]);
    let out = make(dir.path(), &[], "second note", &["src/a.rs:2-3"]);
    assert!(out.status.success());
    assert_eq!(
        stderr(&out),
        format!(
            "note: open entries already cite src/a.rs:1-2: {first} (P2) first note\n{}",
            recorded(&out, "second note")
        )
    );
    let second = stdout(&out).trim().to_owned();
    let out = make(dir.path(), &[], "third note", &["src/a.rs"]);
    assert!(out.status.success());
    let expected = vec![
        format!("note: open entries already cite src/a.rs:1-2: {first} (P2) first note"),
        format!("note: open entries already cite src/a.rs:2-3: {second} (P2) second note"),
    ];
    let err = stderr(&out);
    let mut lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.pop(), Some(recorded(&out, "third note").trim_end()));
    lines.sort_unstable();
    assert_eq!(lines, expected);
}

#[test]
fn disjoint_ranges_resolved_entries_and_other_files_do_not_trigger_the_note() {
    let dir = repo();
    let resolved = create(dir.path(), "done", &["src/a.rs:1-2"]);
    ok(dir.path(), &["resolve", &resolved]);
    create(dir.path(), "elsewhere", &["src/big.rs:1-2"]);
    create(dir.path(), "lower", &["src/a.rs:3"]);
    let out = make(dir.path(), &[], "new", &["src/a.rs:1-2"]);
    assert!(out.status.success());
    assert_eq!(stderr(&out), recorded(&out, "new"));
}

#[test]
fn the_overlap_note_shows_the_whole_file_citation_and_cuts_the_note() {
    let dir = repo();
    let long = "x".repeat(70);
    let id = create(dir.path(), &format!("{long}\nsecond line"), &["src/a.rs"]);
    let out = make(dir.path(), &[], "other", &["src/a.rs:2"]);
    assert_eq!(
        stderr(&out),
        format!(
            "note: open entries already cite src/a.rs: {id} (P2) {}\n{}",
            "x".repeat(60),
            recorded(&out, "other")
        )
    );
}

#[test]
fn at_most_three_overlapping_entries_are_listed() {
    let dir = repo();
    let mut made: Vec<(String, String)> = (1..=5)
        .map(|n| {
            let note = format!("entry {n}");
            (create(dir.path(), &note, &["src/a.rs:1-2"]), note)
        })
        .collect();
    made.sort();
    let out = make(dir.path(), &[], "newest", &["src/a.rs:1"]);
    let mut expected: Vec<String> = made
        .iter()
        .take(3)
        .map(|(id, note)| format!("note: open entries already cite src/a.rs:1-2: {id} (P2) {note}"))
        .collect();
    expected.push("note: and 2 more".to_owned());
    expected.push(recorded(&out, "newest").trim_end().to_owned());
    assert_eq!(stderr(&out), format!("{}\n", expected.join("\n")));
}

fn corrupt(dir: &Path, id: &str) {
    std::fs::write(dir.join(format!("backlog/{id}.toml")), "not = [valid\n").expect("write");
}

#[test]
fn rm_refuses_an_unparseable_entry_and_points_at_force() {
    let dir = repo();
    corrupt(dir.path(), "abc123");
    let out = run(dir.path(), &["rm", "abc123"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: abc123 is not an entry file\n  help: run `check` for details\n  help: use backlog rm --force abc123 to delete it\n"
    );
    assert_eq!(entry_files(dir.path()), vec!["abc123.toml".to_owned()]);
}

#[test]
fn rm_force_deletes_an_unparseable_entry() {
    let dir = repo();
    corrupt(dir.path(), "abc123");
    let out = run(dir.path(), &["rm", "--force", "abc"]);
    assert_eq!(stdout(&out), "removed abc123 (unparseable)\n");
    assert_eq!(entry_files(dir.path()), Vec::<String>::new());
}

#[test]
fn rm_force_on_a_corrupted_entry_drops_its_pin_refs() {
    let dir = repo();
    let id = create(dir.path(), "n", &["src/a.rs:1"]);
    assert_ne!(pin_refs(dir.path()), "");
    corrupt(dir.path(), &id);
    let out = run(dir.path(), &["rm", "--force", &id]);
    assert_eq!(stdout(&out), format!("removed {id} (unparseable)\n"));
    assert_eq!(pin_refs(dir.path()), "");
}

#[test]
fn rm_force_on_a_valid_entry_is_a_plain_rm() {
    let dir = repo();
    let id = create(dir.path(), "n", &["src/a.rs:1"]);
    let out = run(dir.path(), &["rm", "--force", &id]);
    assert_eq!(stdout(&out), format!("removed {}\n", line(&id, "n")));
    assert_eq!(stderr(&out), "");
    assert_eq!(entry_files(dir.path()), Vec::<String>::new());
}

#[test]
fn rm_force_never_deletes_an_entry_from_a_newer_schema() {
    let dir = repo();
    std::fs::write(dir.path().join("backlog/abc123.toml"), "schema = 3\n").expect("write");
    let out = run(dir.path(), &["rm", "--force", "abc123"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: skipped 1 file(s) that are not usable entries: abc123.toml\n  help: run `check` for details\n  help: run `backlog self update`\n"
    );
    assert_eq!(entry_files(dir.path()), vec!["abc123.toml".to_owned()]);
}

#[test]
fn rm_force_leaves_directories_and_paths_outside_the_backlog_alone() {
    let dir = repo();
    std::fs::create_dir(dir.path().join("backlog/abc123.toml")).expect("mkdir");
    std::fs::write(dir.path().join("outside.toml"), "x = 1\n").expect("write");
    let out = run(dir.path(), &["rm", "--force", "abc123"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(dir.path().join("backlog/abc123.toml").is_dir());
    let out = run(dir.path(), &["rm", "--force", "../outside"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: invalid id \"../outside\"\n  help: ids are letters, digits, `_` and `-`, and do not start with `-`\n"
    );
    assert!(dir.path().join("outside.toml").is_file());
}

const COMMENTED: &str = "# top comment\nschema = 2\ntags_required = 1\n# the vocabulary\ntags = [\n  \"ingest\", # first\n  \"ui\",     # second\n]\n";

fn tagged(dir: &Path, note: &str, tags: &str) -> String {
    let out = run(
        dir,
        &[
            "create",
            "--tags",
            tags,
            "--priority",
            "2",
            note,
            "src/a.rs",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    stdout(&out).trim().to_owned()
}

fn config_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("backlog/.config.toml")).expect("read")
}

fn tags_of(dir: &Path, id: &str) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join(format!("backlog/{id}.toml"))).expect("read");
    parse_entry(&text).expect("parse").tags
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn tags_rename_rewrites_the_vocabulary_and_every_entry_keeping_comments() {
    let dir = repo_with(COMMENTED);
    let open = tagged(dir.path(), "open", "ui,ingest");
    let resolved = tagged(dir.path(), "resolved", "ui");
    let other = tagged(dir.path(), "other", "ingest");
    ok(dir.path(), &["resolve", &resolved]);
    let out = run(dir.path(), &["tags", "rename", "ui", "frontend"]);
    let mut renamed = [open.clone(), resolved.clone()];
    renamed.sort();
    assert_eq!(
        stdout(&out),
        format!(
            "renamed ui to frontend in the vocabulary\nretagged {}\nretagged {}\n",
            line(
                &renamed[0],
                if renamed[0] == open {
                    "open"
                } else {
                    "resolved"
                }
            ),
            line(
                &renamed[1],
                if renamed[1] == open {
                    "open"
                } else {
                    "resolved"
                }
            )
        )
    );
    assert_eq!(stderr(&out), "");
    assert_eq!(
        config_text(dir.path()),
        COMMENTED.replace("\"ui\"", "\"frontend\"")
    );
    assert_eq!(tags_of(dir.path(), &open), strings(&["frontend", "ingest"]));
    assert_eq!(tags_of(dir.path(), &resolved), strings(&["frontend"]));
    assert_eq!(tags_of(dir.path(), &other), strings(&["ingest"]));
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn tags_rename_keeps_a_table_vocabulary_in_place() {
    let config = "schema = 2\n\n# about ingest\n[tags.ingest]\ndescription = \"Ingest\"\nglobs = [\"src/**\"]\n\n# about ui\n[tags.ui]\ndescription = \"UI\"\n\n[tags.docs]\ndescription = \"Docs\"\n";
    let dir = repo_with(config);
    let id = tagged(dir.path(), "n", "ui");
    let out = run(dir.path(), &["tags", "rename", "ui", "web"]);
    assert_eq!(
        stdout(&out),
        format!(
            "renamed ui to web in the vocabulary\nretagged {}\n",
            line(&id, "n")
        )
    );
    assert_eq!(
        config_text(dir.path()),
        config.replace("tags.ui", "tags.web")
    );
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn tags_rename_keeps_an_inline_vocabulary_in_place() {
    let config = "schema = 2\ntags = { ingest = \"Ingest\", ui = { description = \"UI\", globs = [\"web/**\"] } }\n";
    let dir = repo_with(config);
    let out = run(dir.path(), &["tags", "rename", "ingest", "intake"]);
    assert_eq!(stdout(&out), "renamed ingest to intake in the vocabulary\n");
    assert_eq!(config_text(dir.path()), config.replace("ingest", "intake"));
}

#[test]
fn tags_rename_merges_into_an_entry_that_already_has_the_new_tag() {
    let dir = repo_with("schema = 2\n");
    let both = tagged(dir.path(), "both", "old,new");
    let out = run(dir.path(), &["tags", "rename", "old", "new"]);
    assert_eq!(stdout(&out), format!("retagged {}\n", line(&both, "both")));
    assert_eq!(tags_of(dir.path(), &both), strings(&["new"]));
}

#[test]
fn tags_rename_with_free_tags_only_touches_entries() {
    let dir = repo_with("schema = 2\n");
    let id = tagged(dir.path(), "n", "alpha");
    let before = config_text(dir.path());
    let out = run(dir.path(), &["tags", "rename", "alpha", "beta"]);
    assert_eq!(stdout(&out), format!("retagged {}\n", line(&id, "n")));
    assert_eq!(config_text(dir.path()), before);
    assert_eq!(tags_of(dir.path(), &id), strings(&["beta"]));
}

#[test]
fn tags_rename_of_a_retired_tag_adds_the_new_one_to_the_closed_vocabulary() {
    let dir = repo();
    let id = tagged(dir.path(), "n", "ui");
    std::fs::write(
        dir.path().join("backlog/.config.toml"),
        "schema = 2\ntags = [\"ingest\"]\n",
    )
    .expect("write");
    let out = run(dir.path(), &["tags", "rename", "ui", "ingest"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: ingest already exists in the vocabulary\n"
    );
    assert_eq!(config_text(dir.path()), "schema = 2\ntags = [\"ingest\"]\n");
    let out = run(dir.path(), &["tags", "rename", "ui", "web"]);
    assert_eq!(
        stdout(&out),
        format!("added web to the vocabulary\nretagged {}\n", line(&id, "n"))
    );
    assert_eq!(stderr(&out), "");
    assert_eq!(
        config_text(dir.path()),
        "schema = 2\ntags = [\"ingest\", \"web\"]\n"
    );
    assert_eq!(tags_of(dir.path(), &id), strings(&["web"]));
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

fn retire_ui(dir: &Path, config: &str) {
    std::fs::write(dir.join("backlog/.config.toml"), config).expect("write");
}

#[test]
fn adding_to_a_multiline_vocabulary_keeps_its_comments_and_layout() {
    let dir = repo_with(COMMENTED);
    let id = tagged(dir.path(), "n", "ui");
    retire_ui(
        dir.path(),
        "# top comment\nschema = 2\ntags_required = 1\n# the vocabulary\ntags = [\n  \"ingest\", # first\n]\n",
    );
    let out = run(dir.path(), &["tags", "rename", "ui", "frontend"]);
    assert_eq!(
        stdout(&out),
        format!(
            "added frontend to the vocabulary\nretagged {}\n",
            line(&id, "n")
        )
    );
    assert_eq!(
        config_text(dir.path()),
        "# top comment\nschema = 2\ntags_required = 1\n# the vocabulary\ntags = [\n  \"ingest\", # first\n  \"frontend\",\n]\n"
    );
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn adding_to_a_table_vocabulary_appends_an_empty_table() {
    let dir = repo_with(
        "schema = 2\n\n# about ingest\n[tags.ingest]\ndescription = \"Ingest\"\nglobs = [\"src/**\"]\n\n[tags.ui]\ndescription = \"UI\"\n",
    );
    let id = tagged(dir.path(), "n", "ui");
    retire_ui(
        dir.path(),
        "schema = 2\n\n# about ingest\n[tags.ingest]\ndescription = \"Ingest\"\nglobs = [\"src/**\"]\n",
    );
    let out = run(dir.path(), &["tags", "rename", "ui", "web"]);
    assert_eq!(
        stdout(&out),
        format!("added web to the vocabulary\nretagged {}\n", line(&id, "n"))
    );
    assert_eq!(
        config_text(dir.path()),
        "schema = 2\n\n# about ingest\n[tags.ingest]\ndescription = \"Ingest\"\nglobs = [\"src/**\"]\n\n[tags.web]\n"
    );
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn adding_to_an_inline_vocabulary_appends_an_empty_description() {
    let dir = repo_with("schema = 2\ntags = { ingest = \"Ingest\", ui = \"UI\" }\n");
    let id = tagged(dir.path(), "n", "ui");
    retire_ui(dir.path(), "schema = 2\ntags = { ingest = \"Ingest\" }\n");
    let out = run(dir.path(), &["tags", "rename", "ui", "web"]);
    assert_eq!(
        stdout(&out),
        format!("added web to the vocabulary\nretagged {}\n", line(&id, "n"))
    );
    assert_eq!(
        config_text(dir.path()),
        "schema = 2\ntags = { ingest = \"Ingest\", web = \"\" }\n"
    );
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn tags_rename_refusals_change_nothing() {
    let dir = repo_with(COMMENTED);
    let id = tagged(dir.path(), "n", "ui");
    let before = config_text(dir.path());
    let cases: [([&str; 2], String); 4] = [
        (
            ["ui", "ingest"],
            "error: ingest already exists in the vocabulary\n".to_owned(),
        ),
        (
            ["ui", "Bad Tag"],
            format!("error: invalid tag \"bad tag\": {TAG_CHARS}\n"),
        ),
        (
            ["ghost", "spirit"],
            "error: unknown tag ghost: it is not in the vocabulary and no entry carries it\n"
                .to_owned(),
        ),
        (
            ["ui", "UI"],
            "error: ui and ui are the same tag\n".to_owned(),
        ),
    ];
    for (args, message) in cases {
        let out = run(dir.path(), &["tags", "rename", args[0], args[1]]);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(stderr(&out), message, "{args:?}");
        assert_eq!(stdout(&out), "");
    }
    assert_eq!(config_text(dir.path()), before);
    assert_eq!(tags_of(dir.path(), &id), strings(&["ui"]));
}

#[test]
fn tags_rename_reports_an_entry_that_fails_and_still_renames_the_rest() {
    let dir = repo_with(COMMENTED);
    let good = tagged(dir.path(), "good", "ui");
    let bad = tagged(dir.path(), "bad", "ui");
    let path = dir.path().join(format!("backlog/{bad}.toml"));
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(
        &path,
        text.replace("note = \"bad\"", "note = \"edited by hand\""),
    )
    .expect("write");
    let out = run(dir.path(), &["tags", "rename", "ui", "frontend"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stdout(&out),
        format!(
            "renamed ui to frontend in the vocabulary\nretagged {}\n",
            line(&good, "good")
        )
    );
    assert_eq!(
        stderr(&out),
        format!("error: entry {bad} fails its seal\n  help: {SEAL_GUIDANCE}\n")
    );
    assert_eq!(tags_of(dir.path(), &good), strings(&["frontend"]));
    assert_eq!(tags_of(dir.path(), &bad), strings(&["ui"]));
}

#[test]
fn tags_without_a_subcommand_still_list_the_vocabulary() {
    let dir = repo();
    assert_eq!(
        ok(dir.path(), &["tags"]),
        "ingest\nui\ntags required per entry: 1\n"
    );
}
