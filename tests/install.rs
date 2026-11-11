use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime};

use backlog::dir::{self, POINTER_FILE};
use backlog::error::Error;
use backlog::init::git_hook;
use backlog::init::skill::{self, ManagedText, RESTORE_HINT};
use backlog::init::stamp;
use backlog::lock::with_entry_lock;
use backlog::repo::Repo;
use backlog::version::{self, Version};
use camino::{Utf8Path, Utf8PathBuf};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const SKILL: &str = ".claude/skills/backlog/SKILL.md";
const RULE: &str = ".claude/rules/backlog.md";
const HOOK: &str = ".git/hooks/pre-commit";
const SETTINGS: &str = ".claude/settings.json";
const NEWER: &str = "99.0.0";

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

fn repo(install: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(
        dir.path().join("backlog/.config.toml"),
        format!("schema = 2\ntags_required = 0\n\n[install]\n{install}"),
    )
    .expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn written_by(managed: ManagedText, version: &str) -> String {
    stamp::render(managed.template, Version::parse(version).expect("version"))
}

fn crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

fn snapshot(root: &Path, rels: &[&str]) -> Vec<(Vec<u8>, SystemTime)> {
    rels.iter()
        .map(|rel| {
            let path = root.join(rel);
            (
                std::fs::read(&path).expect("read"),
                std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .expect("mtime"),
            )
        })
        .collect()
}

fn skill_repo() -> TempDir {
    repo("skill = true\n")
}

const CLEAN: &str = "0 errors, 0 warnings\n";

fn current_everything(out: &str) -> String {
    format!(
        "config: already on schema 2\nentries: 0 to upgrade, 0 already current, 0 skipped\n{out}nothing to migrate: the backlog is already on schema 2\n"
    )
}

#[test]
fn a_release_bump_alone_neither_warns_nor_rewrites() {
    let f = skill_repo();
    put(f.path(), SKILL, &written_by(skill::SKILL, "0.0.1"));
    put(f.path(), RULE, &written_by(skill::RULE, "0.0.1"));
    let config = read(f.path(), "backlog/.config.toml");
    let rels = [SKILL, RULE, "backlog/.config.toml"];
    let before = snapshot(f.path(), &rels);

    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything("skill: up to date\nskill: up to date\n")
    );
    assert_eq!(snapshot(f.path(), &rels), before);
    assert_eq!(read(f.path(), "backlog/.config.toml"), config);
}

#[test]
fn a_crlf_checkout_neither_warns_nor_is_rewritten() {
    let f = skill_repo();
    put(f.path(), SKILL, &crlf(&skill::SKILL.render()));
    put(f.path(), RULE, &crlf(&skill::RULE.render()));
    let rels = [SKILL, RULE];
    let before = snapshot(f.path(), &rels);

    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything("skill: up to date\nskill: up to date\n")
    );
    assert_eq!(snapshot(f.path(), &rels), before);
}

#[test]
fn an_outdated_crlf_file_is_rewritten_with_crlf_and_a_missing_one_with_lf() {
    let f = skill_repo();
    put(
        f.path(),
        SKILL,
        &format!("{}\r\nstale\r\n", skill::MANAGED_MARKER),
    );
    let version = version::CURRENT;
    let out = ok(f.path(), &["migrate"]);
    assert_eq!(
        out,
        format!(
            "config: min_version = {version}\nentries: 0 to upgrade, 0 already current, 0 skipped\nskill: update {SKILL}\nskill: create {RULE} (missing; `backlog init` would create it)\nupgraded 0 entries and the config\nrefreshed 2 managed file(s)\ndone; review with `git status` and commit the changes\n"
        )
    );
    assert_eq!(read(f.path(), SKILL), crlf(&skill::SKILL.render()));
    assert_eq!(read(f.path(), RULE), skill::RULE.render());
    assert_eq!(
        read(f.path(), "backlog/.config.toml"),
        format!(
            "schema = 2\ntags_required = 0\nmin_version = \"{version}\"\n\n[install]\nskill = true\n"
        )
    );
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
}

#[test]
fn an_older_binarys_unstamped_file_with_the_same_text_is_current() {
    let f = skill_repo();
    let unstamped = |managed: ManagedText| {
        managed
            .render()
            .lines()
            .filter(|line| !line.starts_with("<!-- backlog-version: "))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    put(f.path(), SKILL, &unstamped(skill::SKILL));
    put(f.path(), RULE, &unstamped(skill::RULE));
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything("skill: up to date\nskill: up to date\n")
    );
}

#[test]
fn a_file_written_by_a_newer_backlog_is_left_untouched_and_silent() {
    let f = skill_repo();
    let newer = format!(
        "{}\nrewritten in a later release\n",
        written_by(skill::SKILL, NEWER)
    );
    put(f.path(), SKILL, &newer);
    put(f.path(), RULE, &skill::RULE.render());
    let rels = [SKILL, RULE, "backlog/.config.toml"];
    let before = snapshot(f.path(), &rels);

    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything(&format!(
            "skill: left untouched {SKILL} (written by backlog {NEWER}, newer than this binary)\nskill: up to date\n"
        ))
    );
    assert_eq!(snapshot(f.path(), &rels), before);
}

#[test]
fn a_locally_modified_file_is_flagged_by_check_and_left_by_migrate() {
    let f = skill_repo();
    let edited = format!("{}\nmy own addition\n", skill::SKILL.render());
    put(f.path(), SKILL, &edited);
    put(f.path(), RULE, &skill::RULE.render());
    let rels = [SKILL, RULE, "backlog/.config.toml"];
    let before = snapshot(f.path(), &rels);

    assert_eq!(
        ok(f.path(), &["check"]),
        format!(
            "warning: skill: {SKILL} is locally modified; {RESTORE_HINT}\n0 errors, 1 warnings\n"
        )
    );
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything(&format!(
            "skill: left untouched {SKILL} (locally modified; {RESTORE_HINT})\nskill: up to date\n"
        ))
    );
    assert_eq!(snapshot(f.path(), &rels), before);

    ok(f.path(), &["init", "-y", "--force-skill"]);
    assert_eq!(read(f.path(), SKILL), skill::SKILL.render());
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
}

#[test]
fn init_without_force_leaves_a_modified_or_newer_file_alone() {
    let f = skill_repo();
    let edited = format!("{}\nmy own addition\n", skill::SKILL.render());
    put(f.path(), SKILL, &edited);
    let newer = format!("{}\nlater\n", written_by(skill::RULE, NEWER));
    put(f.path(), RULE, &newer);
    ok(
        f.path(),
        &["init", "-y", "--no-git-hook", "--no-claude-hook"],
    );
    assert_eq!(read(f.path(), SKILL), edited);
    assert_eq!(read(f.path(), RULE), newer);
}

fn hook_repo() -> TempDir {
    let f = repo("git_hook = true\n");
    ok(f.path(), &["init", "-y", "--no-claude-hook", "--no-skill"]);
    f
}

#[test]
fn the_git_hook_follows_the_same_stamp_rules() {
    let f = hook_repo();
    let installed = read(f.path(), HOOK);
    let stamp_line = format!("# backlog-version: {}", version::CURRENT);
    assert_eq!(installed.lines().nth(2), Some(stamp_line.as_str()));
    assert_eq!(installed, git_hook::render_shim("backlog"));

    let older = installed.replace(&stamp_line, "# backlog-version: 0.0.1");
    put(f.path(), HOOK, &older);
    let before = snapshot(f.path(), &[HOOK]);
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything("git hook: up to date\n")
    );
    assert_eq!(snapshot(f.path(), &[HOOK]), before);

    let newer = format!(
        "{}echo later\n",
        installed.replace(&stamp_line, &format!("# backlog-version: {NEWER}"))
    );
    put(f.path(), HOOK, &newer);
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything(&format!(
            "git hook: left untouched {HOOK} (written by backlog {NEWER}, newer than this binary)\n"
        ))
    );
    assert_eq!(read(f.path(), HOOK), newer);

    put(f.path(), HOOK, &format!("{installed}echo mine\n"));
    assert_eq!(
        ok(f.path(), &["check"]),
        format!(
            "warning: git hook: {HOOK} is locally modified; `backlog init` restores it\n0 errors, 1 warnings\n"
        )
    );
    ok(f.path(), &["init", "-y", "--no-claude-hook", "--no-skill"]);
    assert_eq!(read(f.path(), HOOK), installed);
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
}

#[test]
fn an_outdated_git_hook_is_rewritten_with_lf_and_raises_min_version() {
    let f = hook_repo();
    put(
        f.path(),
        HOOK,
        &format!("#!/bin/sh\r\n{}\r\nold\r\n", git_hook::MARKER),
    );
    ok(f.path(), &["migrate"]);
    assert_eq!(read(f.path(), HOOK), git_hook::render_shim("backlog"));
    assert_eq!(
        read(f.path(), "backlog/.config.toml"),
        format!(
            "schema = 2\ntags_required = 0\nmin_version = \"{}\"\n\n[install]\ngit_hook = true\n",
            version::CURRENT
        )
    );
}

fn claude_repo() -> TempDir {
    repo("claude_hook = true\n")
}

#[test]
fn migrate_adds_our_claude_hooks_and_keeps_every_other_setting() {
    let f = claude_repo();
    put(
        f.path(),
        SETTINGS,
        "{\"other\": 1, \"hooks\": {\"PreToolUse\": [{\"matcher\": \"X\", \"hooks\": [{\"type\": \"command\", \"command\": \"mine\"}]}]}}\n",
    );
    assert_eq!(
        ok(f.path(), &["check"]),
        format!(
            "warning: claude hook: {SETTINGS} is out of date, run `backlog migrate`\n0 errors, 1 warnings\n"
        )
    );
    let out = ok(f.path(), &["migrate"]);
    assert_eq!(
        out,
        "config: already on schema 2\nentries: 0 to upgrade, 0 already current, 0 skipped\nclaude hook: update .claude/settings.json\nrefreshed 1 managed file(s)\ndone; review with `git status` and commit the changes\n"
    );
    let settings: serde_json::Value =
        serde_json::from_str(&read(f.path(), SETTINGS)).expect("json");
    assert_eq!(settings["other"], 1);
    let commands = |event: &str| -> Vec<String> {
        settings["hooks"][event]
            .as_array()
            .expect("groups")
            .iter()
            .map(|group| {
                group["hooks"][0]["command"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(
        commands("PreToolUse"),
        vec![
            "mine".to_owned(),
            backlog::init::claude::PRE_COMMAND.to_owned()
        ]
    );
    assert_eq!(
        commands("PostToolUse"),
        vec![backlog::init::claude::POST_COMMAND.to_owned()]
    );
    assert_eq!(ok(f.path(), &["check"]), CLEAN);
    let before = snapshot(f.path(), &[SETTINGS]);
    assert_eq!(
        ok(f.path(), &["migrate"]),
        current_everything("claude hook: up to date\n")
    );
    assert_eq!(snapshot(f.path(), &[SETTINGS]), before);
}

#[test]
fn an_unreadable_settings_file_is_left_untouched_and_does_not_hide_other_warnings() {
    let f = repo("claude_hook = true\nskill = true\n");
    put(f.path(), SETTINGS, "{ not json");
    put(
        f.path(),
        SKILL,
        &format!("{}\nstale\n", skill::MANAGED_MARKER),
    );
    put(f.path(), RULE, &skill::RULE.render());
    assert_eq!(
        ok(f.path(), &["check"]),
        format!(
            "warning: skill: {SKILL} is out of date, run `backlog migrate`\n0 errors, 1 warnings\n"
        )
    );
    let out = ok(f.path(), &["migrate", "--no-files"]);
    assert_eq!(
        out,
        "config: already on schema 2\nentries: 0 to upgrade, 0 already current, 0 skipped\nnothing to migrate: the backlog is already on schema 2\n"
    );
    assert_eq!(read(f.path(), SETTINGS), "{ not json");
}

#[test]
fn a_skipped_entry_ends_the_run_with_one_hint_and_no_done_line() {
    let f = repo("skill = false\n");
    put(f.path(), "backlog/bbbbbb.toml", "this is not toml = = =\n");
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    let shown = stdout(&out);
    assert_eq!(
        shown.lines().last(),
        Some("finished with 1 skipped entries")
    );
    assert_eq!(
        shown
            .lines()
            .filter(|line| line.starts_with("done;"))
            .count(),
        0
    );
    assert_eq!(
        stderr(&out),
        "fix it with `backlog edit <id> --tags ...` or the field named above; `backlog edit <id> --adopt` only if you edited the file by hand and the user agrees\n"
    );
}

#[test]
fn a_clean_run_that_writes_ends_with_the_done_line() {
    let f = skill_repo();
    put(
        f.path(),
        SKILL,
        &format!("{}\nstale\n", skill::MANAGED_MARKER),
    );
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out).lines().last(),
        Some("done; review with `git status` and commit the changes")
    );
    assert_eq!(stderr(&out), "");
}

fn utf8(path: &Path) -> Utf8PathBuf {
    dir::canonicalize(Utf8Path::from_path(path).expect("utf8")).expect("canonical")
}

async fn lock_repo() -> (TempDir, Repo) {
    let f = repo("skill = false\n");
    let repo = Repo::open(&utf8(f.path()).join("backlog"))
        .await
        .expect("repo");
    (f, repo)
}

#[tokio::test]
async fn the_lock_lives_under_the_git_common_dir_backlog_locks() {
    let (f, repo) = lock_repo().await;
    let lock = utf8(f.path()).join(".git/backlog/locks/aaaaaa.lock");
    let seen = with_entry_lock(&repo, "aaaaaa", async { Ok(lock.is_dir()) })
        .await
        .expect("lock");
    assert!(seen);
    assert!(!lock.exists());
}

fn exited_pid() -> u32 {
    let mut child = Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn");
    let pid = child.id();
    child.wait().expect("wait");
    pid
}

#[tokio::test]
async fn a_lock_held_by_a_dead_process_is_broken_at_once() {
    let (f, repo) = lock_repo().await;
    let lock = f.path().join(".git/backlog/locks/aaaaaa.lock");
    std::fs::create_dir_all(&lock).expect("mkdir");
    std::fs::write(lock.join("pid"), exited_pid().to_string()).expect("pid");
    let started = Instant::now();
    with_entry_lock(&repo, "aaaaaa", async { Ok(()) })
        .await
        .expect("lock");
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[tokio::test]
async fn a_lock_held_by_a_live_process_reports_its_holder() {
    let (f, repo) = lock_repo().await;
    let lock = f.path().join(".git/backlog/locks/aaaaaa.lock");
    std::fs::create_dir_all(&lock).expect("mkdir");
    std::fs::write(lock.join("pid"), std::process::id().to_string()).expect("pid");
    let outcome = with_entry_lock(&repo, "aaaaaa", async { Ok(()) }).await;
    match outcome {
        Err(Error::Locked {
            id,
            holder,
            lock: reported,
        }) => {
            assert_eq!(id, "aaaaaa");
            assert_eq!(holder, std::process::id().to_string());
            assert!(reported.ends_with(".git/backlog/locks/aaaaaa.lock"));
        }
        other => panic!("expected a lock error, got {other:?}"),
    }
}

struct Layout {
    _tmp: TempDir,
    outer: Utf8PathBuf,
    repo: Utf8PathBuf,
}

fn layout(git_marker_is_file: bool) -> Layout {
    let tmp = TempDir::new().expect("tempdir");
    let outer = utf8(tmp.path());
    std::fs::create_dir_all(outer.join("shared")).expect("mkdir");
    std::fs::write(outer.join("shared/.config.toml"), "schema = 2\n").expect("config");
    std::fs::write(outer.join(POINTER_FILE), "dir = \"shared\"\n").expect("pointer");
    std::fs::create_dir_all(outer.join("backlog")).expect("mkdir");
    std::fs::write(outer.join("backlog/.config.toml"), "schema = 2\n").expect("config");
    let repo = outer.join("project");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");
    if git_marker_is_file {
        std::fs::write(repo.join(".git"), "gitdir: elsewhere\n").expect("git file");
    } else {
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    }
    Layout {
        _tmp: tmp,
        outer,
        repo,
    }
}

#[test]
fn discovery_never_looks_above_the_repository_root() {
    for marker_is_file in [false, true] {
        let l = layout(marker_is_file);
        let start = l.repo.join("src");
        assert_eq!(dir::find_upward(&start).expect("walk"), None);
        assert_eq!(dir::discover_backlog_dir(&start, None), None);
        assert_eq!(
            dir::find_upward(&l.outer).expect("walk"),
            Some(l.outer.join("shared"))
        );
    }
}

#[test]
fn discovery_still_finds_a_pointer_at_the_repository_root() {
    let l = layout(false);
    std::fs::create_dir_all(l.repo.join("docs/todo")).expect("mkdir");
    std::fs::write(l.repo.join("docs/todo/.config.toml"), "schema = 2\n").expect("config");
    std::fs::write(l.repo.join(POINTER_FILE), "dir = \"docs/todo\"\n").expect("pointer");
    assert_eq!(
        dir::find_upward(&l.repo.join("src")).expect("walk"),
        Some(l.repo.join("docs/todo"))
    );
}

#[test]
fn migrate_outside_the_repository_root_does_not_adopt_a_backlog_above_it() {
    let tmp = TempDir::new().expect("tempdir");
    let outer = utf8(tmp.path());
    std::fs::create_dir_all(outer.join("backlog")).expect("mkdir");
    std::fs::write(outer.join("backlog/.config.toml"), "schema = 2\n").expect("config");
    let inner = outer.join("project");
    std::fs::create_dir_all(&inner).expect("mkdir");
    git(inner.as_std_path(), &["init", "-q", "-b", "main"]);
    let out = run(inner.as_std_path(), &["migrate", "--dry-run"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        stderr(&out).lines().next(),
        Some(
            format!(
                "error: {} is not inside a git repository",
                inner.join("backlog")
            )
            .as_str()
        )
    );
}
