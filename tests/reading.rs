use std::path::Path;
use std::process::{Command, Output};

use backlog::conflict::has_markers;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const CONFIG: &str = "schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n";
const HOOK_CONFIG: &str =
    "schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n[install]\ngit_hook = true\n";

fn git_raw(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@e.x")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@e.x")
        .output()
        .expect("git runs")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_raw(dir, args);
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
        .env_remove("CI")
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
    assert!(out.status.success(), "backlog {args:?}: {}", stderr(&out));
    stdout(&out)
}

fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&ok(dir, args)).expect("json")
}

fn repo_with(config: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    std::fs::write(
        dir.path().join("src/a.rs"),
        (1..=20).map(|n| format!("line {n}\n")).collect::<String>(),
    )
    .expect("write");
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(dir.path().join("backlog/.config.toml"), config).expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn repo() -> TempDir {
    repo_with(CONFIG)
}

fn line(id: &str, note: &str) -> String {
    format!("`{id}` (P2) {note}")
}

fn create(dir: &Path, note: &str, location: &str) -> String {
    ok(
        dir,
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            note,
            location,
        ],
    )
    .trim()
    .to_owned()
}

fn tamper(dir: &Path, id: &str) {
    let path = dir.join(format!("backlog/{id}.toml"));
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("priority = 2", "priority = 1")).expect("write");
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn marker_detection_needs_all_three_markers_in_order() {
    assert!(has_markers(
        "a = 1\n<<<<<<< HEAD\nb = 2\n=======\nb = 3\n>>>>>>> other\n"
    ));
    assert!(has_markers("<<<<<<< a\n||||||| base\n=======\n>>>>>>> b\n"));
    assert!(!has_markers("<<<<<<< HEAD\nb = 2\n"));
    assert!(!has_markers("=======\n<<<<<<<\n>>>>>>>\n"));
    assert!(!has_markers("note = \"a ======= b\"\n"));
}

#[test]
fn a_tampered_entry_is_flagged_in_list_search_and_show() {
    let dir = repo();
    let good = create(dir.path(), "good note", "src/a.rs:1");
    let bad = create(dir.path(), "bad note", "src/a.rs:2");
    tamper(dir.path(), &bad);

    for args in [vec!["list"], vec!["search", "note"]] {
        let out = run(dir.path(), &args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert_eq!(
            stderr(&out),
            "1 entry fails its seal; run backlog check\n",
            "{args:?}"
        );
        let flagged: Vec<String> = stdout(&out)
            .lines()
            .filter(|line| line.ends_with(" [SEAL MISMATCH]"))
            .filter_map(|line| line.split("  ").next().map(str::to_owned))
            .collect();
        assert_eq!(flagged, vec![bad.clone()], "{args:?}");
    }

    let raw = json(dir.path(), &["list", "-r", "--sort", "id"]);
    let rows: Vec<(String, bool, bool)> = raw
        .as_array()
        .expect("array")
        .iter()
        .map(|row| {
            (
                row["id"].as_str().expect("id").to_owned(),
                row["seal_ok"].as_bool().expect("seal_ok is a boolean"),
                row["seal"].is_string(),
            )
        })
        .collect();
    let mut expected = vec![(good.clone(), true, true), (bad.clone(), false, true)];
    expected.sort();
    assert_eq!(rows, expected);

    let shown = ok(dir.path(), &["show", &bad]);
    assert_eq!(
        shown.lines().next(),
        Some(
            "WARNING: this file was changed outside backlog (seal mismatch); the content below is unverified"
        )
    );
    let line_of = |shown: &str| shown.lines().nth(1).map(str::to_owned);
    assert_eq!(line_of(&shown), Some(format!("`{bad}` (P1) bad note")));
    let clean = ok(dir.path(), &["show", &good]);
    assert_eq!(
        clean.lines().next().map(str::to_owned),
        Some(line(&good, "good note"))
    );
    assert_eq!(
        clean
            .lines()
            .nth(1)
            .and_then(|header| header.split("  ").next()),
        Some(good.as_str())
    );
    assert_eq!(
        json(dir.path(), &["show", &bad, "-r"])["seal_ok"],
        serde_json::json!(false)
    );
    assert_eq!(
        json(dir.path(), &["show", &good, "-r"])["seal_ok"],
        serde_json::json!(true)
    );
}

#[test]
fn intact_entries_print_no_seal_noise() {
    let dir = repo();
    create(dir.path(), "good note", "src/a.rs:1");
    let out = run(dir.path(), &["list"]);
    assert_eq!(stderr(&out), "");
    assert_eq!(
        json(dir.path(), &["list", "-r"])[0]["seal_ok"],
        serde_json::json!(true)
    );
}

struct Conflicted {
    dir: TempDir,
    content: String,
    removed_here: String,
    removed_there: String,
}

fn conflicted() -> Conflicted {
    let dir = repo();
    let path = dir.path();
    let content = create(path, "alpha", "src/a.rs:3-5");
    let removed_here = create(path, "beta", "src/a.rs:6");
    let removed_there = create(path, "gamma", "src/a.rs:7");
    commit_all(path, "entries");
    git(path, &["checkout", "-q", "-b", "other"]);
    ok(path, &["edit", &content, "--priority", "1"]);
    ok(path, &["edit", &removed_here, "--note", "beta there"]);
    ok(path, &["rm", &removed_there]);
    commit_all(path, "other");
    git(path, &["checkout", "-q", "main"]);
    ok(path, &["edit", &content, "--priority", "4"]);
    ok(path, &["rm", &removed_here]);
    ok(path, &["edit", &removed_there, "--note", "gamma here"]);
    commit_all(path, "main");
    let merge = git_raw(path, &["merge", "other"]);
    assert_eq!(merge.status.code(), Some(1), "{}", stdout(&merge));
    Conflicted {
        dir,
        content,
        removed_here,
        removed_there,
    }
}

fn content_message(id: &str) -> String {
    format!(
        "{id}.toml: unresolved merge conflict; take one side with git checkout --ours|--theirs backlog/{id}.toml, git add it, then re-apply the other side's change with backlog edit {id}"
    )
}

fn removed_message(id: &str) -> String {
    format!(
        "{id} was removed on one side and edited on the other; keep it with git add backlog/{id}.toml, or drop it with backlog rm {id} (it also stages the deletion)"
    )
}

#[test]
fn check_reports_every_kind_of_merge_conflict_as_an_error() {
    let c = conflicted();
    let out = run(c.dir.path(), &["check"]);
    assert_eq!(out.status.code(), Some(1));
    let mut lines = [
        (
            c.content.clone(),
            format!("error: {}", content_message(&c.content)),
        ),
        (
            c.removed_here.clone(),
            format!(
                "error: {}.toml: {}",
                c.removed_here,
                removed_message(&c.removed_here)
            ),
        ),
        (
            c.removed_there.clone(),
            format!(
                "error: {}.toml: {}",
                c.removed_there,
                removed_message(&c.removed_there)
            ),
        ),
    ];
    lines.sort();
    let mut expected: Vec<String> = lines.into_iter().map(|(_, line)| line).collect();
    expected.push("3 errors, 0 warnings".to_owned());
    assert_eq!(stdout(&out), format!("{}\n", expected.join("\n")));
}

#[test]
fn list_and_search_skip_conflicted_entries_and_name_them() {
    let c = conflicted();
    let mut ids = [
        c.content.clone(),
        c.removed_here.clone(),
        c.removed_there.clone(),
    ];
    ids.sort();
    let note = format!(
        "skipped 3 entries with an unresolved merge conflict: {}; run `backlog check`\n",
        ids.join(", ")
    );
    for args in [vec!["list"], vec!["search", "a"]] {
        let out = run(c.dir.path(), &args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert_eq!(stdout(&out), "", "{args:?}");
        assert_eq!(stderr(&out), note, "{args:?}");
    }
}

#[test]
fn entry_commands_name_the_conflict_instead_of_not_a_usable_entry() {
    let c = conflicted();
    let path = c.dir.path();
    let content = format!("error: {}\n", content_message(&c.content));
    let removed_there = format!("error: {}\n", removed_message(&c.removed_there));
    let removed_here = format!("error: {}\n", removed_message(&c.removed_here));
    let cases: Vec<(Vec<&str>, &String)> = vec![
        (vec!["show", &c.content], &content),
        (vec!["edit", &c.content, "--priority", "3"], &content),
        (vec!["resolve", &c.content], &content),
        (vec!["reopen", &c.content], &content),
        (vec!["rm", &c.content], &content),
        (vec!["show", &c.removed_there], &removed_there),
        (
            vec!["edit", &c.removed_there, "--priority", "3"],
            &removed_there,
        ),
        (vec!["resolve", &c.removed_there], &removed_there),
        (vec!["reopen", &c.removed_here], &removed_here),
    ];
    for (args, message) in cases {
        let out = run(path, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(stdout(&out), "", "{args:?}");
        assert_eq!(&stderr(&out), message, "{args:?}");
    }
}

#[test]
fn the_documented_recipe_resolves_every_conflict() {
    let c = conflicted();
    let path = c.dir.path();
    let content_file = format!("backlog/{}.toml", c.content);
    git(path, &["checkout", "--ours", "--", &content_file]);
    git(path, &["add", &content_file]);
    ok(path, &["edit", &c.content, "--priority", "1"]);
    git(path, &["add", &content_file]);

    git(path, &["add", &format!("backlog/{}.toml", c.removed_here)]);

    assert_eq!(
        ok(path, &["rm", &c.removed_there]),
        format!(
            "removed {}\nstaged the deletion of backlog/{id}.toml\n",
            line(&c.removed_there, "gamma here"),
            id = c.removed_there
        )
    );

    assert_eq!(ok(path, &["check"]), "0 errors, 0 warnings\n");
    let listed = json(path, &["list", "-r", "--sort", "id"]);
    let mut kept = [c.content.clone(), c.removed_here.clone()];
    kept.sort();
    let ids: Vec<&str> = listed
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(ids, kept.iter().map(String::as_str).collect::<Vec<_>>());
    git(path, &["commit", "-q", "-m", "merged"]);
}

#[test]
fn rm_clears_the_unmerged_index_entries_of_a_removed_and_edited_entry_in_both_directions() {
    let c = conflicted();
    let path = c.dir.path();
    for (id, note) in [
        (&c.removed_here, "beta there"),
        (&c.removed_there, "gamma here"),
    ] {
        let out = ok(path, &["rm", id]);
        assert_eq!(
            out.lines().take(2).collect::<Vec<_>>(),
            [
                format!("removed {}", line(id, note)),
                format!("staged the deletion of backlog/{id}.toml")
            ]
        );
    }
    assert_eq!(
        git(path, &["diff", "--name-only", "--diff-filter=U"]),
        format!("backlog/{}.toml", c.content)
    );
    let checked = run(path, &["check"]);
    assert_eq!(checked.status.code(), Some(1));
    assert_eq!(
        stdout(&checked),
        format!(
            "error: {}\n1 errors, 0 warnings\n",
            content_message(&c.content)
        )
    );
    let content_file = format!("backlog/{}.toml", c.content);
    git(path, &["checkout", "--ours", "--", &content_file]);
    git(path, &["add", &content_file]);
    assert_eq!(ok(path, &["check"]), "0 errors, 0 warnings\n");
    git(path, &["commit", "-q", "-m", "merged"]);
    assert_eq!(git(path, &["status", "--porcelain"]), "");
}

#[test]
fn rm_of_an_entry_without_a_conflict_stages_nothing() {
    let dir = repo();
    let path = dir.path();
    let id = create(path, "alpha", "src/a.rs:3");
    commit_all(path, "entry");
    assert_eq!(
        ok(path, &["rm", &id]),
        format!("removed {}\n", line(&id, "alpha"))
    );
    assert_eq!(
        git(path, &["status", "--porcelain"]),
        format!("D backlog/{id}.toml")
    );
}

#[test]
fn conflict_markers_in_an_unmerged_looking_file_are_still_a_conflict() {
    let dir = repo();
    let id = create(dir.path(), "alpha", "src/a.rs:3");
    let file = dir.path().join(format!("backlog/{id}.toml"));
    let text = std::fs::read_to_string(&file).expect("read");
    std::fs::write(
        &file,
        format!("<<<<<<< HEAD\n{text}=======\n{text}>>>>>>> other\n"),
    )
    .expect("write");
    let checked = run(dir.path(), &["check"]);
    assert_eq!(checked.status.code(), Some(1));
    assert_eq!(
        stdout(&checked),
        format!("error: {}\n1 errors, 0 warnings\n", content_message(&id))
    );
    let listed = run(dir.path(), &["list"]);
    assert_eq!(stdout(&listed), "");
    assert_eq!(
        stderr(&listed),
        format!("skipped 1 entry with an unresolved merge conflict: {id}; run `backlog check`\n")
    );
    let shown = run(dir.path(), &["show", &id]);
    assert_eq!(shown.status.code(), Some(1));
    assert_eq!(stderr(&shown), format!("error: {}\n", content_message(&id)));
}

#[test]
fn show_derives_the_commit_that_introduced_the_resolution() {
    let dir = repo();
    let path = dir.path();
    let id = create(path, "alpha", "src/a.rs:3");
    commit_all(path, "add entry");
    ok(path, &["resolve", &id, "--note", "done"]);

    let pending = json(path, &["show", &id, "-r"]);
    assert_eq!(pending["resolved_in_commit"], serde_json::Value::Null);
    let text = ok(path, &["show", &id]);
    let line = text
        .lines()
        .find(|line| line.starts_with("resolved: "))
        .expect("resolved line");
    assert_eq!(
        line.rsplit_once(" (").map(|(_, tail)| tail),
        Some("not committed yet)")
    );

    let fix = commit_all(path, "fix and resolve");
    std::fs::write(path.join("src/b.rs"), "x\n").expect("write");
    commit_all(path, "unrelated");
    ok(path, &["edit", &id, "--note", "reworded"]);
    commit_all(path, "touch the entry again");

    let committed = json(path, &["show", &id, "-r"]);
    assert_eq!(committed["resolved_in_commit"], fix.as_str());
    let text = ok(path, &["show", &id]);
    let line = text
        .lines()
        .find(|line| line.starts_with("resolved: "))
        .expect("resolved line");
    assert_eq!(
        line.rsplit_once(" in ").map(|(_, sha)| sha),
        Some(&fix[..8])
    );
}

#[test]
fn an_open_entry_has_no_resolution_commit() {
    let dir = repo();
    let id = create(dir.path(), "alpha", "src/a.rs:3");
    let shown = json(dir.path(), &["show", &id, "-r"]);
    assert_eq!(shown["resolved_in_commit"], serde_json::Value::Null);
    assert_eq!(
        ok(dir.path(), &["show", &id])
            .lines()
            .filter(|line| line.starts_with("resolved: "))
            .count(),
        0
    );
}

const HOOK_WARNING: &str =
    "warning: git hook: not installed in this clone; run backlog migrate\n0 errors, 1 warnings\n";

#[test]
fn check_warns_when_the_configured_git_hook_is_missing() {
    let dir = repo_with(HOOK_CONFIG);
    let out = run(dir.path(), &["check"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), HOOK_WARNING);

    let empty_ci = Command::new(BIN)
        .current_dir(dir.path())
        .arg("check")
        .env_remove("BACKLOG_PATH")
        .env("CI", "")
        .output()
        .expect("backlog runs");
    assert_eq!(stdout(&empty_ci), HOOK_WARNING);

    let hooks = git(dir.path(), &["rev-parse", "--git-path", "hooks"]);
    std::fs::create_dir_all(dir.path().join(&hooks)).expect("mkdir");
    std::fs::write(dir.path().join(&hooks).join("pre-commit"), "#!/bin/sh\n").expect("write");
    assert_eq!(ok(dir.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn the_missing_hook_warning_is_silent_in_ci_and_without_the_option() {
    let dir = repo_with(HOOK_CONFIG);
    let ci = Command::new(BIN)
        .current_dir(dir.path())
        .arg("check")
        .env_remove("BACKLOG_PATH")
        .env("CI", "true")
        .output()
        .expect("backlog runs");
    assert_eq!(stdout(&ci), "0 errors, 0 warnings\n");

    let plain = repo();
    assert_eq!(ok(plain.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn tags_of_a_path_missing_at_head_is_an_error() {
    let dir = repo();
    let out = run(dir.path(), &["tags", "--of", "src/missing.rs"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        stderr(&out),
        "error: src/missing.rs: not found at HEAD (paths are relative to the repository root, or to the current directory)\n"
    );
}

#[test]
fn tags_of_reports_every_missing_path_and_prints_nothing_else() {
    let dir = repo();
    let out = run(
        dir.path(),
        &["tags", "--of", "src/a.rs", "nope.rs", "src/also-nope.rs"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        stderr(&out),
        "error: nope.rs: not found at HEAD (paths are relative to the repository root, or to the current directory)\nerror: src/also-nope.rs: not found at HEAD (paths are relative to the repository root, or to the current directory)\n"
    );
}

#[test]
fn tags_of_an_existing_path_still_works() {
    let dir = repo();
    assert_eq!(
        ok(dir.path(), &["tags", "--of", "src/a.rs:2"]),
        "src/a.rs:2  -\ninferred: -\n"
    );
}
