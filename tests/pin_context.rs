use std::path::Path;
use std::process::Command;

use backlog::entry::{CommitSha, EntryId, Location};
use backlog::pin_context::PinContext;
use backlog::refs::pin_ref;
use backlog::repo::Repo;
use backlog::schema::{Entry, LATEST};
use backlog::store::write_entry;
use camino::Utf8Path;
use jiff::Timestamp;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");

fn isolated(dir: &Path, program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@e.x")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@e.x")
        .env("GIT_AUTHOR_DATE", "2026-11-05T07:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-05T07:00:00Z");
    command
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = isolated(dir, "git")
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn numbered(count: usize) -> String {
    (1..=count).map(|n| format!("line {n}\n")).collect()
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

fn repository() -> (TempDir, String) {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "--template=", "-b", "main"]);
    write(dir.path(), "src/a.rs", &numbered(10));
    write(dir.path(), "src/b.rs", &numbered(10));
    write(dir.path(), "backlog/.config.toml", "schema = 2\n");
    let base = commit_all(dir.path(), "init");
    (dir, base)
}

fn publish(dir: &Path, commit: &str) {
    git(dir, &["update-ref", "refs/remotes/origin/main", commit]);
}

fn location(path: &str) -> Location {
    Location {
        path: path.to_owned(),
        start: Some(1),
        end: Some(2),
    }
}

async fn open(dir: &Path) -> Repo {
    let dir = Utf8Path::from_path(dir).expect("utf-8 path");
    Repo::open(dir).await.expect("repository opens")
}

#[tokio::test]
async fn without_remote_branches_the_pin_is_head() {
    let (dir, base) = repository();
    let repo = open(dir.path()).await;
    let pin = PinContext::new(&repo)
        .choose(&[location("src/a.rs")])
        .await
        .expect("chooses");
    assert_eq!((pin.sha, pin.off_remote), (base, false));
}

#[tokio::test]
async fn a_head_on_a_remote_branch_is_the_pin() {
    let (dir, base) = repository();
    publish(dir.path(), &base);
    let repo = open(dir.path()).await;
    let pin = PinContext::new(&repo)
        .choose(&[location("src/a.rs")])
        .await
        .expect("chooses");
    assert_eq!((pin.sha, pin.off_remote), (base, false));
}

#[tokio::test]
async fn an_unpublished_head_with_identical_cited_files_pins_the_merge_base() {
    let (dir, base) = repository();
    publish(dir.path(), &base);
    write(dir.path(), "src/b.rs", &format!("{}more\n", numbered(10)));
    commit_all(dir.path(), "unpublished");
    let repo = open(dir.path()).await;
    let pin = PinContext::new(&repo)
        .choose(&[location("src/a.rs")])
        .await
        .expect("chooses");
    assert_eq!((pin.sha, pin.off_remote), (base, false));
}

#[tokio::test]
async fn an_unpublished_head_with_a_changed_cited_file_pins_head_off_remote() {
    let (dir, base) = repository();
    publish(dir.path(), &base);
    write(dir.path(), "src/a.rs", &format!("{}more\n", numbered(10)));
    let tip = commit_all(dir.path(), "unpublished");
    let repo = open(dir.path()).await;
    let pin = PinContext::new(&repo)
        .choose(&[location("src/a.rs")])
        .await
        .expect("chooses");
    assert_eq!((pin.sha, pin.off_remote), (tip, true));
}

#[tokio::test]
async fn a_cited_file_missing_at_the_base_pins_head_off_remote() {
    let (dir, base) = repository();
    publish(dir.path(), &base);
    write(dir.path(), "src/new.rs", &numbered(10));
    let tip = commit_all(dir.path(), "unpublished");
    let repo = open(dir.path()).await;
    let pin = PinContext::new(&repo)
        .choose(&[location("src/new.rs")])
        .await
        .expect("chooses");
    assert_eq!((pin.sha, pin.off_remote), (tip, true));
}

#[tokio::test]
async fn one_context_answers_each_entry_from_its_own_locations() {
    let (dir, base) = repository();
    publish(dir.path(), &base);
    write(dir.path(), "src/a.rs", &format!("{}more\n", numbered(10)));
    let tip = commit_all(dir.path(), "unpublished");
    let repo = open(dir.path()).await;
    let context = PinContext::new(&repo);
    let mut answers = Vec::new();
    for locations in [
        vec![location("src/b.rs")],
        vec![location("src/a.rs")],
        vec![location("src/b.rs"), location("src/b.rs")],
        vec![location("src/b.rs"), location("src/a.rs")],
        vec![location("src/a.rs"), location("src/b.rs")],
    ] {
        let pin = context.choose(&locations).await.expect("chooses");
        answers.push((pin.sha, pin.off_remote));
    }
    assert_eq!(
        answers,
        vec![
            (base.clone(), false),
            (tip.clone(), true),
            (base, false),
            (tip.clone(), true),
            (tip, true),
        ]
    );
}

async fn off_remote_repository(entries: usize) -> TempDir {
    let (dir, base) = repository();
    publish(dir.path(), &base);
    write(dir.path(), "src/a.rs", &format!("{}more\n", numbered(10)));
    let tip = commit_all(dir.path(), "unpublished");
    let repo = open(&dir.path().join("backlog")).await;
    for n in 0..entries {
        let entry = Entry {
            schema: LATEST,
            id: EntryId::new(format!("{:06x}", n + 1)),
            added: Timestamp::from_second(1_788_000_000).expect("timestamp"),
            added_at_commit: CommitSha::new(tip.clone()),
            tags: Vec::new(),
            priority: 2,
            note: format!("note {n}"),
            blocked_by: Vec::new(),
            seal: String::new(),
            locations: vec![location("src/a.rs")],
            resolution: None,
        }
        .sealed();
        write_entry(&repo.dir, &entry).await.expect("entry written");
        pin_ref(&repo, entry.id.as_str(), &tip)
            .await
            .expect("pin written");
    }
    dir
}

async fn check_spawns(entries: usize) -> usize {
    let dir = off_remote_repository(entries).await;
    let out = isolated(dir.path(), BIN)
        .arg("check")
        .env_remove("BACKLOG_PATH")
        .env_remove("CI")
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "backlog=debug")
        .output()
        .expect("backlog runs");
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout, "0 errors, 0 warnings\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr
        .lines()
        .filter(|line| line.contains("git command="))
        .count()
}

#[tokio::test]
async fn check_spawns_the_same_number_of_git_processes_whatever_the_number_of_off_remote_entries() {
    let few = check_spawns(5).await;
    let many = check_spawns(30).await;
    assert_eq!(few, many);
}
