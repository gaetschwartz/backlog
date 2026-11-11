use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const LONG_NOTE: &str = "fingerprint ignores same-size edits that keep the mtime and therefore misses a rewritten file entirely";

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

fn ok(dir: &Path, args: &[&str]) -> Output {
    let out = run(dir, args);
    assert!(out.status.success(), "backlog {args:?}: {}", stderr(&out));
    out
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
        "schema = 2\ntags = [\"ingest\"]\n",
    )
    .expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn create(dir: &Path, priority: &str, note: &str) -> Output {
    ok(
        dir,
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            priority,
            note,
            "src/a.rs:3-5",
        ],
    )
}

fn line(id: &str, priority: u8, summary: &str) -> String {
    format!("`{id}` (P{priority}) {summary}")
}

#[test]
fn create_prints_the_bare_id_on_stdout_and_the_line_on_stderr() {
    let dir = repo();
    let out = create(dir.path(), "2", "first line\nsecond line");
    let id = stdout(&out).trim_end().to_owned();
    assert_eq!(stdout(&out), format!("{id}\n"));
    assert_eq!(
        stderr(&out),
        format!("recorded {}\n", line(&id, 2, "first line"))
    );
}

#[test]
fn create_truncates_a_long_summary_on_stderr_only() {
    let dir = repo();
    let out = create(dir.path(), "3", LONG_NOTE);
    let id = stdout(&out).trim_end().to_owned();
    assert_eq!(stdout(&out), format!("{id}\n"));
    assert_eq!(
        stderr(&out),
        format!(
            "recorded {}\n",
            line(
                &id,
                3,
                "fingerprint ignores same-size edits that keep the mtime and therefore m…"
            )
        )
    );
}

#[test]
fn show_starts_with_the_entry_line() {
    let dir = repo();
    let id = stdout(&create(dir.path(), "2", "first note"))
        .trim_end()
        .to_owned();
    let shown = stdout(&ok(dir.path(), &["show", &id]));
    let head: Vec<&str> = shown.lines().take(2).collect();
    let header = head.get(1).and_then(|header| header.split("  ").next());
    assert_eq!(
        head.first().copied(),
        Some(line(&id, 2, "first note").as_str())
    );
    assert_eq!(header, Some(id.as_str()));
}

#[test]
fn show_puts_the_seal_warning_before_the_entry_line() {
    let dir = repo();
    let id = stdout(&create(dir.path(), "2", "first note"))
        .trim_end()
        .to_owned();
    let path = dir.path().join(format!("backlog/{id}.toml"));
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("priority = 2", "priority = 4")).expect("write");
    let shown = stdout(&ok(dir.path(), &["show", &id]));
    let head: Vec<&str> = shown.lines().take(2).collect();
    assert_eq!(
        head,
        [
            "WARNING: this file was changed outside backlog (seal mismatch); the content below is unverified",
            line(&id, 4, "first note").as_str()
        ]
    );
}

#[test]
fn edit_resolve_reopen_and_rm_print_the_verb_and_the_line() {
    let dir = repo();
    let id = stdout(&create(dir.path(), "2", "first note"))
        .trim_end()
        .to_owned();
    let edited = ok(
        dir.path(),
        &["edit", &id, "--priority", "1", "--note", "changed\nmore"],
    );
    assert_eq!(
        stdout(&edited),
        format!("edited {}\n", line(&id, 1, "changed"))
    );
    let resolved = ok(dir.path(), &["resolve", &id, "--note", "done"]);
    assert_eq!(
        stdout(&resolved),
        format!("resolved {}\n", line(&id, 1, "changed"))
    );
    let again = ok(dir.path(), &["resolve", &id]);
    assert_eq!(stdout(&again), format!("{id} is already resolved\n"));
    let reopened = ok(dir.path(), &["reopen", &id]);
    assert_eq!(
        stdout(&reopened),
        format!("reopened {}\n", line(&id, 1, "changed"))
    );
    let removed = ok(dir.path(), &["rm", &id]);
    assert_eq!(
        stdout(&removed),
        format!("removed {}\n", line(&id, 1, "changed"))
    );
    assert_eq!(stderr(&removed), "");
}

#[test]
fn the_raw_rows_of_list_search_and_show_carry_the_line() {
    let dir = repo();
    let id = stdout(&create(dir.path(), "2", "first note"))
        .trim_end()
        .to_owned();
    let expected = serde_json::Value::String(line(&id, 2, "first note"));
    for args in [vec!["list", "-r"], vec!["search", "first", "-r"]] {
        let rows: serde_json::Value =
            serde_json::from_str(&stdout(&ok(dir.path(), &args))).expect("json");
        assert_eq!(rows[0]["line"], expected, "{args:?}");
    }
    let shown: serde_json::Value =
        serde_json::from_str(&stdout(&ok(dir.path(), &["show", &id, "-r"]))).expect("json");
    assert_eq!(shown["line"], expected);
}
