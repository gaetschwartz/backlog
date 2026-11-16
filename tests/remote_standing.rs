use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use backlog::git::Git;
use backlog::refs::{PinStanding, RemoteStanding, has_remote_branches, pin_standing};
use backlog::repo::Repo;
use camino::Utf8Path;
use tempfile::TempDir;
use tokio::time::timeout;

const ABSENT: &str = "1111111111111111111111111111111111111111";
const FAR_OFF: Duration = Duration::from_secs(30);

fn isolated(dir: &Path, program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(dir)
        .args(args)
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
    let out = isolated(dir, "git", args).output().expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init(dir: &Path) {
    git(dir, &["init", "-q", "--template=", "-b", "main"]);
}

fn commit(dir: &Path, message: &str) -> String {
    git(dir, &["commit", "-q", "--allow-empty", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

struct History {
    dir: TempDir,
    old: String,
    side: String,
    tip: String,
    unpushed: [String; 2],
}

fn history() -> History {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path();
    init(path);
    let old = commit(path, "old");
    git(path, &["checkout", "-q", "-b", "side"]);
    let side = commit(path, "side");
    git(path, &["checkout", "-q", "main"]);
    commit(path, "main");
    git(path, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    git(path, &["branch", "-q", "-D", "side"]);
    let tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["update-ref", "refs/remotes/origin/main", &tip]);
    let first = commit(path, "first unpushed");
    let second = commit(path, "second unpushed");
    History {
        dir,
        old,
        side,
        tip,
        unpushed: [first, second],
    }
}

async fn open(dir: &Path) -> Repo {
    let dir = Utf8Path::from_path(dir).expect("utf-8 path");
    Repo::open(dir).await.expect("repository opens")
}

async fn off_remote(git: &Git, commits: &[&str]) -> HashSet<String> {
    git.commits_off_remote(commits)
        .await
        .expect("classification runs")
}

fn set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[tokio::test]
async fn an_old_commit_on_the_remote_is_not_off_remote() {
    let history = history();
    let repo = open(history.dir.path()).await;
    assert_eq!(off_remote(&repo.git, &[&history.old]).await, set(&[]));
}

#[tokio::test]
async fn the_remote_tip_is_not_off_remote() {
    let history = history();
    let repo = open(history.dir.path()).await;
    assert_eq!(off_remote(&repo.git, &[&history.tip]).await, set(&[]));
}

#[tokio::test]
async fn unpushed_descendants_are_off_remote() {
    let history = history();
    let repo = open(history.dir.path()).await;
    let [first, second] = &history.unpushed;
    let found = off_remote(&repo.git, &[&history.old, first, &history.tip, second]).await;
    assert_eq!(found, set(&[first, second]));
}

#[tokio::test]
async fn a_commit_reached_only_through_a_merged_side_branch_is_not_off_remote() {
    let history = history();
    let repo = open(history.dir.path()).await;
    let [first, _] = &history.unpushed;
    let found = off_remote(&repo.git, &[&history.side, first]).await;
    assert_eq!(found, set(&[first]));
}

#[tokio::test]
async fn a_missing_commit_leaves_the_others_classified_and_is_reported_missing() {
    let history = history();
    let repo = open(history.dir.path()).await;
    let [first, _] = &history.unpushed;
    let commits = [ABSENT, &history.old, first];

    let standings = RemoteStanding::classify(&repo, commits, true)
        .await
        .expect("classification runs");
    let found = [
        standings.of(&repo, ABSENT, true).await,
        standings.of(&repo, &history.old, true).await,
        standings.of(&repo, first, true).await,
    ]
    .map(|standing| standing.expect("standing resolves"));
    assert_eq!(
        found,
        [
            PinStanding::MissingCommit,
            PinStanding::Settled,
            PinStanding::OffRemote
        ]
    );
    assert_eq!(
        pin_standing(&repo, ABSENT, true).await.expect("standing"),
        PinStanding::MissingCommit
    );
}

#[tokio::test]
async fn without_remote_branches_nothing_is_off_remote() {
    let history = history();
    git(
        history.dir.path(),
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );
    let repo = open(history.dir.path()).await;
    let remotes = has_remote_branches(&repo).await.expect("remotes listed");
    assert!(!remotes);
    let [first, _] = &history.unpushed;
    let standings = RemoteStanding::classify(&repo, [first.as_str()], remotes)
        .await
        .expect("classification runs");
    assert_eq!(
        standings
            .of(&repo, first, remotes)
            .await
            .expect("standing resolves"),
        PinStanding::Settled
    );
}

#[tokio::test]
async fn a_resolved_entry_is_never_off_remote() {
    let history = history();
    let repo = open(history.dir.path()).await;
    let [first, _] = &history.unpushed;
    let standings = RemoteStanding::classify(&repo, [first.as_str()], true)
        .await
        .expect("classification runs");
    assert_eq!(
        standings
            .of(&repo, first, false)
            .await
            .expect("standing resolves"),
        PinStanding::Settled
    );
}

fn fast_import_chain(dir: &Path, count: usize) {
    let mut stream = String::new();
    for index in 1..=count {
        let message = format!("commit {index}");
        stream.push_str(&format!(
            "commit refs/heads/main\nmark :{index}\ncommitter t <t@e.x> 1700000000 +0000\ndata {}\n{message}\n",
            message.len()
        ));
        if index > 1 {
            stream.push_str(&format!("from :{}\n", index - 1));
        }
        stream.push('\n');
    }
    let mut child = isolated(dir, "git", &["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("fast-import starts");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(stream.as_bytes())
        .expect("stream written");
    assert!(child.wait().expect("fast-import ends").success());
}

#[tokio::test]
async fn thousands_of_commits_do_not_stall_the_classification() {
    let dir = TempDir::new().expect("tempdir");
    init(dir.path());
    fast_import_chain(dir.path(), 2_500);
    let chain = git(dir.path(), &["rev-list", "--reverse", "main"]);
    let commits: Vec<&str> = chain.lines().collect();
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", commits[0]],
    );
    let repo = open(dir.path()).await;

    let found = timeout(FAR_OFF, off_remote(&repo.git, &commits))
        .await
        .expect("classification finishes");
    assert_eq!(found, set(&commits[1..]));

    let standings = timeout(
        FAR_OFF,
        RemoteStanding::classify(&repo, commits.clone(), true),
    )
    .await
    .expect("classification finishes")
    .expect("classification runs");
    let first = standings
        .of(&repo, commits[0], true)
        .await
        .expect("standing resolves");
    let last = standings
        .of(&repo, commits[commits.len() - 1], true)
        .await
        .expect("standing resolves");
    assert_eq!(
        (first, last),
        (PinStanding::Settled, PinStanding::OffRemote)
    );
}
