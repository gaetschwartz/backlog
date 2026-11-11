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

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(BIN)
        .current_dir(dir)
        .args(args)
        .env_remove("BACKLOG_PATH")
        .output()
        .expect("backlog runs")
}

fn break_second_location(dir: &Path, id: &str) {
    let path = dir.join(format!("backlog/{id}.toml"));
    let text = std::fs::read_to_string(&path).expect("read");
    let (head, last) = text.rsplit_once("start = 4").expect("two locations");
    std::fs::write(&path, format!("{head}start = 99{last}")).expect("write");
}

fn locate_json(dir: &Path, id: &str) -> (Option<i32>, Vec<Value>) {
    let out = run(dir, &["locate", id, "-r"]);
    let json: Value = serde_json::from_slice(&out.stdout).expect("locate json");
    let found = json[0]["locations"].as_array().expect("locations").clone();
    (out.status.code(), found)
}

fn amend_base(dir: &Path) {
    git(dir, &["commit", "-q", "--amend", "-m", "rewritten base"]);
}

fn non_ascii_scenario(rewrite_history: bool) {
    let name = "dir sp/\u{e9} file.txt";
    let renamed = "dir sp/\u{fc} other.txt";
    let dir = repo_with(name, &numbered(40));
    let id = create(dir.path(), &[&format!("{name}:25")]);
    if rewrite_history {
        amend_base(dir.path());
    }
    edit_lines(dir.path(), name, |l| l.insert(4, "x".into()));
    commit(dir.path(), "insert");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": name, "start": 26}),
            None
        )
    );
    git(dir.path(), &["mv", name, renamed]);
    commit(dir.path(), "rename");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": renamed, "start": 26}),
            None
        )
    );
}

#[test]
fn non_ascii_paths_translate_through_blame() {
    non_ascii_scenario(false);
}

#[test]
fn non_ascii_paths_translate_through_the_fallback() {
    non_ascii_scenario(true);
}

#[cfg(unix)]
fn quoted_scenario(rewrite_history: bool) {
    let name = "dir sp/a\"b\tc.txt";
    let renamed = "dir sp/\\d\u{e9}.txt";
    let dir = repo_with(name, &numbered(40));
    let id = create(dir.path(), &[&format!("{name}:25")]);
    if rewrite_history {
        amend_base(dir.path());
    }
    edit_lines(dir.path(), name, |l| l.insert(4, "x".into()));
    commit(dir.path(), "insert");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": name, "start": 26}),
            None
        )
    );
    git(dir.path(), &["mv", name, renamed]);
    commit(dir.path(), "rename");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        (
            "unchanged".to_owned(),
            json!({"path": renamed, "start": 26}),
            None
        )
    );
}

#[cfg(unix)]
#[test]
fn paths_with_quotes_tabs_and_backslashes_translate_through_blame() {
    quoted_scenario(false);
}

#[cfg(unix)]
#[test]
fn paths_with_quotes_tabs_and_backslashes_translate_through_the_fallback() {
    quoted_scenario(true);
}

#[test]
fn one_bad_location_does_not_hide_the_others() {
    let dir = repo_with("a.txt", &numbered(10));
    let id = create(dir.path(), &["a.txt:3", "a.txt:4"]);
    break_second_location(dir.path(), &id);
    edit_lines(dir.path(), "a.txt", |l| l.insert(0, "top".into()));
    commit(dir.path(), "insert");
    let (code, found) = locate_json(dir.path(), &id);
    assert_eq!(code, Some(1));
    assert_eq!(found[0]["status"], "unchanged");
    assert_eq!(found[1]["status"], "error");
    assert_eq!(found[1]["index"], 1);
    assert_eq!(found[1]["old"], json!({"path": "a.txt", "start": 99}));
    assert!(found[1]["message"].is_string());
    assert!(found[1].get("new").is_none());
    let text = run(dir.path(), &["locate", &id]);
    assert_eq!(text.status.code(), Some(1));
    let shown = String::from_utf8_lossy(&text.stdout).into_owned();
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], format!("{id}  a.txt:3  unchanged -> a.txt:4"));
    assert!(lines[1].starts_with(&format!("{id}  a.txt:99  error: ")));
}

#[test]
fn show_now_survives_a_bad_location() {
    let dir = repo_with("a.txt", &numbered(10));
    let id = create(dir.path(), &["a.txt:3", "a.txt:4"]);
    break_second_location(dir.path(), &id);
    edit_lines(dir.path(), "a.txt", |l| l.insert(0, "top".into()));
    commit(dir.path(), "insert");
    let out = run(dir.path(), &["show", &id, "--now"]);
    assert!(out.status.success());
    let shown = String::from_utf8_lossy(&out.stdout).into_owned();
    let tail: Vec<&str> = shown.lines().rev().take(2).collect();
    assert!(tail[0].starts_with("  a.txt:99  error: "));
    assert_eq!(tail[1], "  a.txt:3  unchanged -> a.txt:4");
}

#[test]
fn a_missing_pinned_commit_names_the_entry() {
    let dir = repo_with("a.txt", &numbered(10));
    let id = create(dir.path(), &["a.txt:3"]);
    let pinned = git(dir.path(), &["rev-parse", "HEAD"]);
    amend_base(dir.path());
    let refs = git(
        dir.path(),
        &["for-each-ref", "--format=%(refname)", "refs/backlog"],
    );
    for name in refs.lines() {
        git(dir.path(), &["update-ref", "-d", name]);
    }
    git(dir.path(), &["reflog", "expire", "--expire=now", "--all"]);
    git(dir.path(), &["gc", "-q", "--prune=now"]);
    let out = run(dir.path(), &["locate", &id]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(
        stderr,
        format!(
            "error: entry {id}: its pinned commit {} is not in this clone
  help: re-pin with backlog repin {id} or backlog edit {id} <locations>
",
            &pinned[..8]
        )
    );
}

fn whitespace_scenario(rewrite_history: bool) -> Value {
    let dir = repo_with("a.txt", &numbered(20));
    let id = create(dir.path(), &["a.txt:10"]);
    if rewrite_history {
        amend_base(dir.path());
    }
    edit_lines(dir.path(), "a.txt", |l| l[9] = "line  10 ".into());
    commit(dir.path(), "whitespace");
    locate(dir.path(), &id)[0].clone()
}

#[test]
fn whitespace_only_edits_agree_between_blame_and_the_fallback() {
    let blamed = whitespace_scenario(false);
    let fallback = whitespace_scenario(true);
    assert_eq!(blamed["status"], fallback["status"]);
    assert_eq!(blamed["new"], fallback["new"]);
    assert_eq!(blamed["status"], "unchanged");
}

#[test]
fn the_first_deletion_is_reported_when_a_file_is_deleted_twice() {
    let dir = repo_with("a.txt", &numbered(10));
    let id = create(dir.path(), &["a.txt:3", "a.txt"]);
    git(dir.path(), &["rm", "-q", "a.txt"]);
    let first = commit(dir.path(), "remove");
    write(dir.path(), "a.txt", &numbered(5));
    commit(dir.path(), "re-add");
    git(dir.path(), &["rm", "-q", "a.txt"]);
    commit(dir.path(), "remove again");
    let found = locate(dir.path(), &id);
    assert_eq!(
        view(&found[0]),
        ("file-deleted".to_owned(), Value::Null, Some(first.clone()))
    );
    assert_eq!(
        view(&found[1]),
        ("file-deleted".to_owned(), Value::Null, Some(first))
    );
}

#[tokio::test]
async fn ancestry_distinguishes_no_from_an_error() {
    let dir = repo_with("a.txt", &numbered(3));
    let base = git(dir.path(), &["rev-parse", "HEAD"]);
    write(dir.path(), "a.txt", &numbered(4));
    let tip = commit(dir.path(), "next");
    git(dir.path(), &["checkout", "-q", "-b", "side", &base]);
    write(dir.path(), "b.txt", "side\n");
    let side = commit(dir.path(), "side");
    let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let repo = backlog::git::Git::new(root);
    assert!(repo.is_ancestor(&base, &tip).await.expect("ancestor"));
    assert!(!repo.is_ancestor(&side, &tip).await.expect("not ancestor"));
    let unknown = "1234567890123456789012345678901234567890";
    assert!(repo.is_ancestor(unknown, &tip).await.is_err());
}
