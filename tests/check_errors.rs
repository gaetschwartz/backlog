use std::path::Path;
use std::process::{Command, Stdio};

use backlog::check::{Finding, Level, check_backlog, check_errors};
use backlog::entry::{CommitSha, EntryId, Location};
use backlog::init::{self, InitArgs, LinePrompter};
use backlog::refs::pin_ref;
use backlog::repo::Repo;
use backlog::schema::{Entry, LATEST};
use backlog::store::write_entry;
use camino::Utf8Path;
use jiff::Timestamp;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const ABSENT: &str = "1111111111111111111111111111111111111111";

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

fn location(path: &str, start: u64, end: u64) -> Location {
    Location {
        path: path.to_owned(),
        start: Some(start),
        end: Some(end),
    }
}

fn entry(id: &str, commit: &str, location: Location, blocked_by: &[&str], tag: &str) -> Entry {
    Entry {
        schema: LATEST,
        id: EntryId::new(id),
        added: Timestamp::from_second(1_788_000_000).expect("timestamp"),
        added_at_commit: CommitSha::new(commit),
        tags: vec![tag.to_owned()],
        priority: 2,
        note: format!("note {id}"),
        blocked_by: blocked_by
            .iter()
            .map(|blocker| EntryId::new(*blocker))
            .collect(),
        seal: String::new(),
        locations: vec![location],
        resolution: None,
    }
}

async fn open(dir: &Path) -> Repo {
    let dir = Utf8Path::from_path(dir).expect("utf-8 path");
    Repo::open(dir).await.expect("repository opens")
}

async fn store(repo: &Repo, entry: &Entry, pinned: Option<&str>) {
    let sealed = write_entry(&repo.dir, entry).await.expect("entry written");
    if let Some(commit) = pinned {
        pin_ref(repo, sealed.id.as_str(), commit)
            .await
            .expect("pin written");
    }
}

async fn initialised() -> (TempDir, String) {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canonical");
    git(&root, &["init", "-q", "--template=", "-b", "main"]);
    write(&root, "src/a.rs", &numbered(10));
    write(&root, "src/b.rs", &numbered(10));
    git(&root, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let utf8 = Utf8Path::from_path(&root).expect("utf-8 path");
    let args = InitArgs {
        yes: true,
        ..InitArgs::default()
    };
    let mut prompter = LinePrompter::new(&b""[..], Vec::new(), false);
    init::execute(utf8, &args, &mut prompter)
        .await
        .expect("init");
    let config = std::fs::read_to_string(root.join("backlog/.config.toml")).expect("config");
    std::fs::write(
        root.join("backlog/.config.toml"),
        config.replacen("schema = 2\n", "schema = 2\ntags = [\"core\"]\n", 1),
    )
    .expect("config rewritten");
    let base = commit_all(&root, "base");
    (tmp, base)
}

struct Dirty {
    tmp: TempDir,
    base: String,
}

async fn dirty() -> Dirty {
    let (tmp, base) = initialised().await;
    let root = tmp.path().canonicalize().expect("canonical");
    git(&root, &["update-ref", "refs/remotes/origin/main", &base]);
    let repo = open(&root.join("backlog")).await;

    store(
        &repo,
        &entry("000011", &base, location("src/b.rs", 1, 2), &[], "core"),
        Some(&base),
    )
    .await;
    write(&root, "src/a.rs", &format!("{}more\n", numbered(10)));
    let middle = commit_all(&root, "middle");
    git(&root, &["branch", "side", &middle]);
    store(
        &repo,
        &entry("000005", &base, location("src/b.rs", 1, 2), &[], "core"),
        Some(&base),
    )
    .await;
    write(&root, "src/c.rs", &numbered(3));
    let tip = commit_all(&root, "tip");

    store(
        &repo,
        &entry("000001", &base, location("src/b.rs", 1, 2), &[], "core"),
        Some(&base),
    )
    .await;
    store(
        &repo,
        &entry("000002", &base, location("src/b.rs", 1, 2), &[], "core"),
        Some(&base),
    )
    .await;
    let path = root.join("backlog/000002.toml");
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("note 000002", "tampered")).expect("tamper");
    store(
        &repo,
        &entry(
            "000003",
            &base,
            location("src/b.rs", 1, 2),
            &["ffffff"],
            "core",
        ),
        Some(&base),
    )
    .await;
    store(
        &repo,
        &entry(
            "000004",
            &base,
            location("src/b.rs", 1, 2),
            &["000004"],
            "core",
        ),
        Some(&base),
    )
    .await;
    store(
        &repo,
        &entry("000006", &base, location("src/b.rs", 1, 2), &[], "core"),
        None,
    )
    .await;
    git(
        &root,
        &["update-ref", &format!("refs/backlog/000006/{base}"), &tip],
    );
    store(
        &repo,
        &entry("000007", &base, location("src/b.rs", 1, 2), &[], "core"),
        None,
    )
    .await;
    store(
        &repo,
        &entry("000008", ABSENT, location("src/b.rs", 1, 2), &[], "core"),
        None,
    )
    .await;
    store(
        &repo,
        &entry("000009", &tip, location("src/b.rs", 1, 2), &[], "core"),
        Some(&tip),
    )
    .await;
    store(
        &repo,
        &entry("000010", &tip, location("src/a.rs", 1, 2), &[], "core"),
        Some(&tip),
    )
    .await;
    store(
        &repo,
        &entry(
            "00000a",
            &base,
            location("src/b.rs", 1, 2),
            &["00000b"],
            "core",
        ),
        Some(&base),
    )
    .await;
    store(
        &repo,
        &entry(
            "00000b",
            &base,
            location("src/b.rs", 1, 2),
            &["00000a"],
            "core",
        ),
        Some(&base),
    )
    .await;
    store(
        &repo,
        &entry("00000c", &base, location("src/b.rs", 50, 60), &[], "core"),
        Some(&base),
    )
    .await;
    store(
        &repo,
        &entry("00000d", &base, location("src/b.rs", 1, 2), &[], "gone"),
        Some(&base),
    )
    .await;
    write(&root, "backlog/stray.toml", "schema = 2\n");
    git(&root, &["update-ref", "refs/backlog/00000f", &base]);
    std::fs::remove_file(root.join("backlog/000005.toml")).expect("delete");
    std::fs::remove_file(root.join("backlog/000011.toml")).expect("delete");
    let rule = root.join(".claude/rules/backlog.md");
    let text = std::fs::read_to_string(&rule).expect("read");
    std::fs::write(&rule, format!("{text}edited by hand\n")).expect("edit");
    std::fs::remove_file(root.join(".git/hooks/pre-commit")).expect("hook removed");
    Dirty { tmp, base }
}

fn summary(findings: &[Finding], base: &str) -> Vec<(Level, String)> {
    findings
        .iter()
        .map(|finding| (finding.level, finding.place.replace(base, "<base>")))
        .collect()
}

fn backlog_dir(dirty: &Dirty) -> camino::Utf8PathBuf {
    Utf8Path::from_path(dirty.tmp.path())
        .expect("utf-8 path")
        .join("backlog")
}

#[tokio::test]
async fn the_errors_only_check_returns_exactly_the_errors_of_the_full_check() {
    let dirty = dirty().await;
    let dir = backlog_dir(&dirty);
    let full = check_backlog(&dir, false).await;
    let mut expected: Vec<Finding> = full
        .iter()
        .filter(|finding| finding.level == Level::Error)
        .cloned()
        .collect();
    expected.sort();
    let mut errors = check_errors(&dir).await;
    errors.sort();
    assert_eq!(
        summary(&full, &dirty.base),
        vec![
            (Level::Error, "000002.toml".to_owned()),
            (Level::Error, "000003.toml".to_owned()),
            (Level::Error, "000004.toml".to_owned()),
            (Level::Error, "00000a".to_owned()),
            (Level::Error, "00000c.toml".to_owned()),
            (Level::Error, "refs/backlog/000005".to_owned()),
            (Level::Error, "refs/backlog/000006/<base>".to_owned()),
            (Level::Error, "refs/backlog/00000f".to_owned()),
            (Level::Error, "stray.toml".to_owned()),
            (Level::Warning, ".config.toml".to_owned()),
            (Level::Warning, "git hook".to_owned()),
            (Level::Warning, "pin refs".to_owned()),
            (Level::Warning, "pins".to_owned()),
            (Level::Warning, "pins".to_owned()),
            (Level::Warning, "refs/backlog/000011".to_owned()),
            (Level::Warning, "skill".to_owned()),
        ]
    );
    assert_eq!(errors, expected);
}

fn debug_spawns(dir: &Path, args: &[&str], input: &str) -> (Option<i32>, usize) {
    let mut child = isolated(dir, BIN)
        .args(args)
        .env_remove("BACKLOG_PATH")
        .env_remove("CLAUDE_PROJECT_DIR")
        .env_remove("CI")
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "backlog=debug")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("backlog runs");
    std::io::Write::write_all(&mut child.stdin.take().expect("stdin"), input.as_bytes())
        .expect("payload written");
    let out = child.wait_with_output().expect("backlog finishes");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let spawns = stderr
        .lines()
        .filter(|line| line.contains("git command="))
        .count();
    (out.status.code(), spawns)
}

#[tokio::test]
async fn the_post_tool_hook_spawns_fewer_git_processes_than_the_full_check() {
    let dirty = dirty().await;
    let root = dirty.tmp.path().canonicalize().expect("canonical");
    let (check_code, full) = debug_spawns(&root, &["check"], "");
    let payload = format!(
        "{{\"session_id\": \"spawns\", \"hook_event_name\": \"PostToolUse\", \"tool_name\": \"Bash\", \"tool_use_id\": \"t1\", \"cwd\": \"{}\", \"tool_input\": {{}}}}",
        root.display()
    );
    let (hook_code, errors_only) = debug_spawns(&root, &["hook", "post"], &payload);
    assert_eq!((check_code, hook_code), (Some(1), Some(0)));
    assert_eq!((full, errors_only), (25, 14));
}
