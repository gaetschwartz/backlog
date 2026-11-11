use std::process::{Command, Output};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");

fn git(dir: &std::path::Path, args: &[&str]) -> String {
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

fn run(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .current_dir(dir)
        .args(args)
        .env_remove("BACKLOG_PATH")
        .output()
        .expect("backlog runs")
}

fn ok(dir: &std::path::Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "backlog {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn repo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    std::fs::write(
        dir.path().join("src/a.rs"),
        (1..=20).map(|n| format!("line {n}\n")).collect::<String>(),
    )
    .expect("write");
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(
        dir.path().join("backlog/.config.toml"),
        "schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n",
    )
    .expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

#[test]
fn create_list_show_edit_rm_round_trip() {
    let dir = repo();
    let id = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "first note",
            "src/a.rs:3-5",
        ],
    )
    .trim()
    .to_owned();
    assert_eq!(id.len(), 6);
    let listed: serde_json::Value =
        serde_json::from_str(&ok(dir.path(), &["list", "-r"])).expect("json");
    assert_eq!(listed[0]["id"], id.as_str());
    assert_eq!(listed[0]["priority"], 2);
    assert!(ok(dir.path(), &["show", &id]).contains("> 3 | line 3"));
    ok(
        dir.path(),
        &["edit", &id, "--note", "changed", "--priority", "1"],
    );
    assert!(ok(dir.path(), &["list"]).contains("P1"));
    assert!(ok(dir.path(), &["check"]).ends_with("0 errors, 0 warnings\n"));
    assert_eq!(
        ok(dir.path(), &["rm", &id]),
        format!("removed `{id}` (P1) changed\n")
    );
    assert_eq!(ok(dir.path(), &["list"]), "");
}

#[test]
fn a_hand_edit_fails_check_until_adopted() {
    let dir = repo();
    let id = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ui",
            "--priority",
            "3",
            "original",
            "src/a.rs",
        ],
    )
    .trim()
    .to_owned();
    let path = dir.path().join(format!("backlog/{id}.toml"));
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("original", "edited by hand")).expect("write");
    let check = run(dir.path(), &["check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("seal: does not match"));
    assert_eq!(
        run(dir.path(), &["edit", &id, "--note", "x"]).status.code(),
        Some(1)
    );
    ok(dir.path(), &["edit", &id, "--adopt"]);
    assert!(ok(dir.path(), &["check"]).ends_with("0 errors, 0 warnings\n"));
}

#[test]
fn missing_pin_refs_are_a_warning_and_repair_refs_restores_them() {
    let dir = repo();
    let id = ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "src/a.rs:1",
        ],
    )
    .trim()
    .to_owned();
    let refs = git(
        dir.path(),
        &["for-each-ref", "--format=%(refname)", "refs/backlog/"],
    );
    assert!(refs.starts_with(&format!("refs/backlog/{id}/")));
    git(dir.path(), &["update-ref", "-d", &refs]);
    let check = ok(dir.path(), &["check"]);
    assert_eq!(
        check,
        format!(
            "warning: pin refs: 1 entry has no local pin ref (normal in a fresh clone or CI); backlog repair-refs recreates them: {id}\n0 errors, 1 warnings\n"
        )
    );
    assert!(ok(dir.path(), &["repair-refs"]).contains("created 1"));
    assert!(ok(dir.path(), &["check"]).ends_with("0 errors, 0 warnings\n"));
}

#[test]
fn search_filters_and_limits() {
    let dir = repo();
    ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "Retry logic is missing",
            "src/a.rs",
        ],
    );
    ok(
        dir.path(),
        &[
            "create",
            "--tags",
            "ui",
            "--priority",
            "4",
            "button colour",
            "src/a.rs",
        ],
    );
    assert!(ok(dir.path(), &["search", "RETRY"]).contains("Retry logic"));
    assert!(ok(dir.path(), &["search", "ret.y", "--regex"]).contains("Retry logic"));
    assert_eq!(
        ok(dir.path(), &["list", "--priority", "4", "-n", "1"])
            .lines()
            .count(),
        2
    );
    assert_eq!(
        run(dir.path(), &["list", "-s", "colour"]).status.code(),
        Some(1)
    );
}

#[test]
fn a_failed_create_writes_nothing() {
    let dir = repo();
    let out = run(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "x",
            "src/missing.rs",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    let files = std::fs::read_dir(dir.path().join("backlog"))
        .expect("dir")
        .count();
    assert_eq!(files, 1);
}
