use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");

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

fn backlog(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(BIN)
        .current_dir(dir)
        .args(args)
        .env_remove("BACKLOG_PATH")
        .output()
        .expect("backlog runs");
    assert!(
        out.status.success(),
        "backlog {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn numbered(count: usize) -> String {
    (1..=count).map(|n| format!("line {n}\n")).collect()
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn commit(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

fn repo_with(file: &str, text: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    write(dir.path(), file, text);
    write(dir.path(), "backlog/.config.toml", "schema = 2\n");
    commit(dir.path(), "init");
    dir
}

fn create(dir: &Path, locations: &[&str]) -> String {
    let mut args = vec!["create", "--priority", "2", "note"];
    args.extend(locations);
    backlog(dir, &args).trim().to_owned()
}

fn locate(dir: &Path, id: &str) -> Vec<Value> {
    let out: Value =
        serde_json::from_str(&backlog(dir, &["locate", id, "-r"])).expect("locate json");
    out[0]["locations"].as_array().expect("locations").clone()
}

fn edit_lines(dir: &Path, rel: &str, edit: impl Fn(&mut Vec<String>)) {
    let path = dir.join(rel);
    let text = std::fs::read_to_string(&path).expect("read");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    edit(&mut lines);
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(path, out).expect("write");
}

fn view(entry: &Value) -> (String, Value, Option<String>) {
    (
        entry["status"].as_str().expect("status").to_owned(),
        entry.get("new").cloned().unwrap_or(Value::Null),
        entry["commit"].as_str().map(str::to_owned),
    )
}

#[test]
fn shift_from_inserts_above() {
    let dir = repo_with("a.txt", &numbered(40));
    let id = create(dir.path(), &["a.txt:25"]);
    edit_lines(dir.path(), "a.txt", |l| {
        l.insert(4, "x".into());
        l.insert(4, "y".into());
    });
    commit(dir.path(), "insert");
    let found = locate(dir.path(), &id);
    assert_eq!(found[0]["index"], 0);
    assert_eq!(found[0]["old"], json!({"path": "a.txt", "start": 25}));
    assert_eq!(found[0]["approximate"], false);
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": "a.txt", "start": 27}),
            None
        )
    );
}

#[test]
fn rename_move_edit_and_delete_scenario() {
    let dir = repo_with("a.txt", &numbered(40));
    let id = create(dir.path(), &["a.txt:25", "a.txt:30", "a.txt:20"]);
    edit_lines(dir.path(), "a.txt", |l| {
        l.insert(4, "x".into());
        l.insert(4, "y".into());
    });
    commit(dir.path(), "insert");
    edit_lines(dir.path(), "a.txt", |l| {
        l.remove(21);
    });
    let deleted_by = commit(dir.path(), "delete");
    git(dir.path(), &["mv", "a.txt", "sub-placeholder.txt"]);
    std::fs::create_dir_all(dir.path().join("sub")).expect("mkdir");
    git(dir.path(), &["mv", "sub-placeholder.txt", "sub/b.txt"]);
    commit(dir.path(), "move");
    edit_lines(dir.path(), "sub/b.txt", |l| {
        l[30] = "line 30 edited".into();
    });
    let edited_by = commit(dir.path(), "edit");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": "sub/b.txt", "start": 26}),
            None
        )
    );
    assert_eq!(
        view(&found[1]),
        (
            "modified".to_owned(),
            json!({"path": "sub/b.txt", "start": 31}),
            Some(edited_by)
        )
    );
    assert_eq!(
        view(&found[2]),
        ("deleted".to_owned(), Value::Null, Some(deleted_by))
    );
    assert_eq!(
        backlog(dir.path(), &["locate", &id]).lines().next(),
        Some(format!("{id}  a.txt:25  unchanged -> sub/b.txt:26 (moved)").as_str())
    );
}

#[test]
fn range_with_an_edited_middle_and_a_deleted_end() {
    let dir = repo_with("a.txt", &numbered(40));
    let id = create(dir.path(), &["a.txt:10-14", "a.txt:20-24"]);
    edit_lines(dir.path(), "a.txt", |l| {
        l[11] = "edited".into();
        l.remove(23);
        l.remove(22);
    });
    commit(dir.path(), "rework");
    let found = locate(dir.path(), &id);
    assert_eq!(
        (found[0]["status"].clone(), found[0]["new"].clone()),
        (
            json!("modified"),
            json!({"path": "a.txt", "start": 10, "end": 14})
        )
    );
    assert_eq!(
        (found[1]["status"].clone(), found[1]["new"].clone()),
        (
            json!("modified"),
            json!({"path": "a.txt", "start": 20, "end": 22})
        )
    );
}

#[test]
fn deleted_file_names_the_removing_commit() {
    let dir = repo_with("a.txt", &numbered(10));
    let id = create(dir.path(), &["a.txt:3", "a.txt"]);
    git(dir.path(), &["rm", "-q", "a.txt"]);
    let removed_by = commit(dir.path(), "remove");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        (
            "file-deleted".to_owned(),
            Value::Null,
            Some(removed_by.clone())
        )
    );
    assert_eq!(
        view(&found[1]),
        ("file-deleted".to_owned(), Value::Null, Some(removed_by))
    );
}

#[test]
fn whole_file_and_directory_locations_follow_renames() {
    let dir = repo_with("src/a.txt", &numbered(10));
    write(dir.path(), "src/b.txt", &numbered(12));
    commit(dir.path(), "second file");
    let id = create(dir.path(), &["src/a.txt", "src"]);
    git(dir.path(), &["mv", "src", "lib"]);
    commit(dir.path(), "rename dir");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        ("unchanged".to_owned(), json!({"path": "lib/a.txt"}), None)
    );
    assert_eq!(
        view(&found[1]),
        ("unchanged".to_owned(), json!({"path": "lib"}), None)
    );
}

#[test]
fn a_rewritten_history_falls_back_to_an_approximate_translation() {
    let dir = repo_with("a.txt", &numbered(40));
    let id = create(dir.path(), &["a.txt:25", "a.txt:30"]);
    git(
        dir.path(),
        &["commit", "-q", "--amend", "-m", "rewritten base"],
    );
    edit_lines(dir.path(), "a.txt", |l| {
        l.insert(4, "x".into());
        l.insert(4, "y".into());
        l[31] = "line 30 edited".into();
    });
    commit(dir.path(), "change");
    let found = locate(dir.path(), &id);
    assert_eq!(
        found
            .iter()
            .map(|f| f["approximate"].clone())
            .collect::<Vec<_>>(),
        vec![json!(true), json!(true)]
    );
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": "a.txt", "start": 27}),
            None
        )
    );
    assert_eq!(
        view(&found[1]),
        (
            "modified".to_owned(),
            json!({"path": "a.txt", "start": 32}),
            None
        )
    );
}

#[test]
fn show_now_appends_the_translated_locations() {
    let dir = repo_with("a.txt", &numbered(10));
    let id = create(dir.path(), &["a.txt:5"]);
    edit_lines(dir.path(), "a.txt", |l| l.insert(0, "top".into()));
    commit(dir.path(), "insert");
    let text = backlog(dir.path(), &["show", &id, "--now"]);
    let tail: Vec<&str> = text.lines().rev().take(2).collect();
    assert_eq!(tail[0], "  a.txt:5  unchanged -> a.txt:6");
    assert!(tail[1].starts_with("now (HEAD "));
    let json: Value =
        serde_json::from_str(&backlog(dir.path(), &["show", &id, "--now", "-r"])).expect("json");
    assert_eq!(json["now"][0]["new"], json!({"path": "a.txt", "start": 6}));
    let plain = backlog(dir.path(), &["show", &id]);
    assert_eq!(plain.lines().filter(|l| l.starts_with("now (")).count(), 0);
}
