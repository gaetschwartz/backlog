use std::fs;
use std::process::Command;
#[cfg(unix)]
use std::process::Output;

use backlog::config::{Config, Install};
use backlog::error::Error;
use backlog::init::{self, InitArgs, LinePrompter, Outcome, Style, claude, git_hook, skill};
use backlog::version::Version;
use backlog::vocab::Vocabulary;
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;
use tempfile::TempDir;

struct Fixture {
    _tmp: TempDir,
    root: Utf8PathBuf,
}

fn git(root: &Utf8Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?} failed");
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root =
        Utf8PathBuf::from_path_buf(tmp.path().canonicalize().expect("canonical")).expect("utf8");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "init"]);
    Fixture { _tmp: tmp, root }
}

fn read(path: &Utf8Path) -> String {
    fs::read_to_string(path).expect("readable")
}

fn yes() -> InitArgs {
    InitArgs {
        yes: true,
        ..InitArgs::default()
    }
}

async fn run_init(root: &Utf8Path, args: &InitArgs) -> Result<init::Report, Error> {
    let mut prompter = LinePrompter::new(&b""[..], Vec::new(), false);
    init::execute(root, args, Style::plain(), &mut prompter).await
}

#[cfg(unix)]
#[cfg(unix)]
fn make_executable(path: &Utf8Path) {
    let status = Command::new("chmod")
        .arg("755")
        .arg(path)
        .status()
        .expect("chmod");
    assert!(status.success());
}

#[cfg(unix)]
fn run_hook(root: &Utf8Path, path_dirs: &str) -> Output {
    Command::new("sh")
        .arg(root.join(".git/hooks/pre-commit"))
        .current_dir(root)
        .env("PATH", path_dirs)
        .output()
        .expect("sh runs")
}

#[tokio::test]
async fn init_sets_everything_up_and_a_second_run_changes_nothing() {
    let fixture = fixture();
    let root = &fixture.root;
    let report = run_init(root, &yes()).await.expect("init");
    assert!(report.applied);
    assert!(
        report
            .features
            .iter()
            .all(|(_, outcome)| *outcome == Outcome::Changed)
    );

    let config =
        Config::parse(&read(&root.join("backlog/.config.toml")), "config").expect("valid config");
    assert_eq!(config.tags, None);
    assert_eq!(config.tags_required, 0);
    assert_eq!(
        config.install,
        Some(Install {
            git_hook: true,
            claude_hook: true,
            skill: true,
            obsolete_justfile: false
        })
    );
    assert_eq!(config.min_version, Some(Version::current().to_string()));
    assert!(read(&root.join(".git/hooks/pre-commit")).contains(git_hook::MARKER));
    assert_eq!(
        read(&root.join(".claude/skills/backlog/SKILL.md")),
        skill::SKILL.render()
    );
    assert_eq!(
        read(&root.join(".claude/rules/backlog.md")),
        skill::RULE.render()
    );
    assert!(!root.join("justfile").exists());

    let snapshot = |root: &Utf8Path| {
        [
            "backlog/.config.toml",
            ".git/hooks/pre-commit",
            ".claude/settings.json",
            ".claude/skills/backlog/SKILL.md",
            ".claude/rules/backlog.md",
        ]
        .map(|rel| read(&root.join(rel)))
    };
    let before = snapshot(root);
    let again = run_init(root, &yes()).await.expect("second init");
    assert!(!again.applied);
    assert!(
        again
            .features
            .iter()
            .all(|(_, outcome)| *outcome == Outcome::AlreadyUpToDate)
    );
    assert_eq!(snapshot(root), before);
}

#[tokio::test]
async fn init_honours_flags_and_remembers_recorded_answers() {
    let fixture = fixture();
    let root = &fixture.root;
    let args = InitArgs {
        tags: Some(vec!["ui".to_owned(), "core".to_owned()]),
        dir: Some(Utf8PathBuf::from("docs/backlog")),
        no_git_hook: true,
        no_skill: true,
        ..yes()
    };
    run_init(root, &args).await.expect("init");
    assert!(!root.join(".git/hooks/pre-commit").exists());
    assert!(!root.join(".claude/skills").exists());
    let config = Config::parse(&read(&root.join("docs/backlog/.config.toml")), "config")
        .expect("valid config");
    assert_eq!(
        config.tags,
        Some(Vocabulary::from_names(["ui".to_owned(), "core".to_owned()]))
    );
    assert_eq!(config.tags_required, 1);
    assert_eq!(
        config.install,
        Some(Install {
            git_hook: false,
            claude_hook: true,
            skill: false,
            obsolete_justfile: false
        })
    );

    let again = run_init(
        root,
        &InitArgs {
            dir: Some(Utf8PathBuf::from("docs/backlog")),
            ..yes()
        },
    )
    .await
    .expect("rerun");
    assert!(!again.applied, "recorded answers are the defaults");
}

#[tokio::test]
async fn dry_run_and_missing_terminal_write_nothing() {
    let fixture = fixture();
    let root = &fixture.root;
    let dry = run_init(
        root,
        &InitArgs {
            dry_run: true,
            ..yes()
        },
    )
    .await
    .expect("dry run");
    assert!(!dry.applied);
    assert!(
        !root.join("backlog").exists()
            && !root.join(".claude").exists()
            && !root.join("justfile").exists()
    );

    let refused = run_init(root, &InitArgs::default()).await;
    assert!(
        matches!(&refused, Err(Error::Command { label, .. }) if label.starts_with("cannot ask"))
    );
    assert!(!root.join("backlog").exists());
}

#[tokio::test]
async fn an_existing_config_keeps_its_tags_and_comments() {
    let fixture = fixture();
    let root = &fixture.root;
    fs::create_dir_all(root.join("backlog")).expect("mkdir");
    fs::write(
        root.join("backlog/.config.toml"),
        "# the tags\nschema = 2\ntags = [\"ingest\"]\nmin_version = \"0.0.1\"\n",
    )
    .expect("write");
    run_init(
        root,
        &InitArgs {
            tags: Some(vec!["other".to_owned()]),
            ..yes()
        },
    )
    .await
    .expect("init");
    let text = read(&root.join("backlog/.config.toml"));
    let config = Config::parse(&text, "config").expect("valid");
    assert_eq!(
        config.tags,
        Some(Vocabulary::from_names(["ingest".to_owned()]))
    );
    assert_eq!(config.min_version.as_deref(), Some("0.0.1"));
    assert!(text.starts_with("# the tags\n"));
    assert!(config.install.is_some());
}

#[test]
fn merging_claude_hooks_keeps_foreign_keys_hooks_and_key_order() {
    let fixture = fixture();
    let settings = fixture.root.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir");
    let original = r#"{
  "permissions": {"allow": ["Bash(ls)"]},
  "hooks": {
    "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "other-tool"}]}],
    "Stop": [{"hooks": [{"type": "command", "command": "notify"}]}]
  },
  "model": "opus"
}"#;
    fs::write(&settings, original).expect("write");
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("merge"),
        Outcome::Changed
    );
    let text = read(&settings);
    assert!(
        text.find("\"permissions\"") < text.find("\"hooks\"")
            && text.find("\"hooks\"") < text.find("\"model\"")
    );
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["permissions"]["allow"][0], "Bash(ls)");
    assert_eq!(json["model"], "opus");
    assert_eq!(json["hooks"]["Stop"][0]["hooks"][0]["command"], "notify");
    let pre = json["hooks"]["PreToolUse"].as_array().expect("array");
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["hooks"][0]["command"], "other-tool");
    assert_eq!(pre[1]["hooks"][0]["command"], claude::PRE_COMMAND);
    assert_eq!(
        json["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
        claude::POST_COMMAND
    );

    let formatted = read(&settings);
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("again"),
        Outcome::AlreadyUpToDate
    );
    assert_eq!(read(&settings), formatted);
}

#[test]
fn legacy_nushell_hooks_are_removed_only_when_asked() {
    let fixture = fixture();
    let settings = fixture.root.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir");
    let legacy = r#"{"hooks": {
      "PreToolUse": [
        {"matcher": "Bash", "hooks": [{"type": "command", "command": "nu --no-config-file --stdin \"$CLAUDE_PROJECT_DIR/tools/backlog-nu/hooks/claude.nu\" pre"}]},
        {"matcher": "Edit", "hooks": [{"type": "command", "command": "keep-me"}]}
      ],
      "PostToolUse": [
        {"matcher": ".*", "hooks": [{"type": "command", "command": "nu --no-config-file --stdin \"$CLAUDE_PROJECT_DIR/tools/backlog-nu/hooks/claude.nu\" post"}]}
      ]}}"#;
    fs::write(&settings, legacy).expect("write");
    init::merge_claude_hooks(&settings, true).expect("merge");
    let json: Value = serde_json::from_str(&read(&settings)).expect("json");
    let commands = |event: &str| -> Vec<String> {
        json["hooks"][event]
            .as_array()
            .expect("array")
            .iter()
            .flat_map(|group| group["hooks"].as_array().expect("hooks").iter())
            .map(|entry| entry["command"].as_str().expect("command").to_owned())
            .collect()
    };
    assert_eq!(
        commands("PreToolUse"),
        vec!["keep-me".to_owned(), claude::PRE_COMMAND.to_owned()]
    );
    assert_eq!(
        commands("PostToolUse"),
        vec![claude::POST_COMMAND.to_owned()]
    );
}

#[test]
fn an_unparsable_settings_file_is_left_untouched() {
    let fixture = fixture();
    let settings = fixture.root.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir");
    fs::write(&settings, "{ not json").expect("write");
    assert!(init::merge_claude_hooks(&settings, false).is_err());
    assert_eq!(read(&settings), "{ not json");
}

#[cfg(unix)]
#[tokio::test]
async fn the_git_hook_chains_a_foreign_hook_and_fails_open_without_backlog() {
    let fixture = fixture();
    let root = &fixture.root;
    let hook = root.join(".git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\ntouch ran-first\n").expect("write");
    make_executable(&hook);
    assert_eq!(
        init::install_git_hook(root, "backlog", false)
            .await
            .expect("install"),
        Outcome::Changed
    );
    assert_eq!(
        read(&root.join(".git/hooks/pre-commit.before-backlog")),
        "#!/bin/sh\ntouch ran-first\n"
    );
    assert_eq!(
        init::install_git_hook(root, "backlog", false)
            .await
            .expect("again"),
        Outcome::AlreadyUpToDate
    );

    let output = run_hook(root, "/usr/bin:/bin");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "backlog: not installed; skipping the backlog check (install: https://github.com/gaetschwartz/backlog#install)\n"
    );
    assert!(root.join("ran-first").exists());

    fs::write(
        root.join(".git/hooks/pre-commit.before-backlog"),
        "#!/bin/sh\nexit 3\n",
    )
    .expect("write");
    assert_eq!(run_hook(root, "/usr/bin:/bin").status.code(), Some(3));
}

#[cfg(unix)]
#[tokio::test]
async fn the_git_hook_execs_backlog_with_the_directory() {
    let fixture = fixture();
    let root = &fixture.root;
    init::install_git_hook(root, "docs/it's backlog", false)
        .await
        .expect("install");
    let bin = root.join("fakebin");
    fs::create_dir_all(&bin).expect("mkdir");
    fs::write(
        bin.join("backlog"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > args.txt\nexit 7\n",
    )
    .expect("write");
    make_executable(&bin.join("backlog"));
    let output = run_hook(root, &format!("{bin}:/usr/bin:/bin"));
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(
        read(&root.join("args.txt")),
        "hook\npre-commit\ndocs/it's backlog\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_git_hook_is_executable_and_refuses_symlinks_and_taken_chain_names() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let fixture = fixture();
    let root = &fixture.root;
    let hooks = root.join(".git/hooks");
    init::install_git_hook(root, "backlog", false)
        .await
        .expect("install");
    assert_eq!(
        fs::metadata(hooks.join("pre-commit"))
            .expect("meta")
            .permissions()
            .mode()
            & 0o777,
        0o755
    );

    fs::remove_file(hooks.join("pre-commit")).expect("rm");
    fs::write(root.join("real-hook"), "#!/bin/sh\n").expect("write");
    symlink(root.join("real-hook"), hooks.join("pre-commit")).expect("symlink");
    assert!(
        init::install_git_hook(root, "backlog", false)
            .await
            .is_err()
    );
    assert_eq!(read(&root.join("real-hook")), "#!/bin/sh\n");

    fs::remove_file(hooks.join("pre-commit")).expect("rm");
    fs::write(hooks.join("pre-commit"), "#!/bin/sh\nfirst\n").expect("write");
    fs::write(
        hooks.join("pre-commit.before-backlog"),
        "#!/bin/sh\nsecond\n",
    )
    .expect("write");
    assert!(
        init::install_git_hook(root, "backlog", false)
            .await
            .is_err()
    );
    assert_eq!(read(&hooks.join("pre-commit")), "#!/bin/sh\nfirst\n");
}

#[tokio::test]
async fn the_legacy_hook_and_its_chain_are_replaced_only_when_asked() {
    let fixture = fixture();
    let root = &fixture.root;
    let hooks = root.join(".git/hooks");
    fs::write(
        hooks.join("pre-commit"),
        format!("#!/bin/sh\n{}\nold\n", git_hook::LEGACY_MARKER),
    )
    .expect("write");
    fs::write(
        hooks.join("pre-commit.before-backlog-nu"),
        "#!/bin/sh\nforeign\n",
    )
    .expect("write");
    init::install_git_hook(root, "backlog", true)
        .await
        .expect("install");
    assert!(read(&hooks.join("pre-commit")).contains(git_hook::MARKER));
    assert_eq!(
        read(&hooks.join("pre-commit.before-backlog")),
        "#!/bin/sh\nforeign\n"
    );
    assert!(!hooks.join("pre-commit.before-backlog-nu").exists());
}

#[cfg(unix)]
#[test]
fn the_skill_refuses_a_foreign_file_and_replaces_a_legacy_symlink() {
    let fixture = fixture();
    let root = &fixture.root;
    let file = root.join(".claude/skills/backlog/SKILL.md");
    fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    fs::write(&file, "mine\n").expect("write");
    assert!(init::write_skill(root, false).is_err());
    assert_eq!(read(&file), "mine\n");
    let forced = init::plan_skill(
        root,
        init::SkillPolicy {
            replace_legacy_symlink: false,
            force: true,
        },
    )
    .expect("plan");
    assert_eq!(forced.outcome(), Outcome::Changed);

    fs::remove_dir_all(root.join(".claude/skills/backlog")).expect("rm");
    fs::create_dir_all(root.join("tools/backlog-nu/skills/backlog")).expect("mkdir");
    std::os::unix::fs::symlink(
        "../../tools/backlog-nu/skills/backlog",
        root.join(".claude/skills/backlog"),
    )
    .expect("link");
    assert!(init::write_skill(root, false).is_err());
    assert_eq!(
        init::write_skill(root, true).expect("replace"),
        Outcome::Changed
    );
    assert!(
        !root
            .join(".claude/skills/backlog")
            .symlink_metadata()
            .expect("meta")
            .file_type()
            .is_symlink()
    );
    assert_eq!(read(&file), skill::SKILL.render());
    assert_eq!(
        init::write_skill(root, true).expect("again"),
        Outcome::AlreadyUpToDate
    );
}

#[test]
fn the_install_record_never_lowers_min_version_and_keeps_comments() {
    let fixture = fixture();
    let dir = fixture.root.join("backlog");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(
        dir.join(".config.toml"),
        "# keep\nschema = 2\ntags = [\"a\"]\nmin_version = \"0.0.9\"\n",
    )
    .expect("write");
    let install = Install {
        git_hook: true,
        claude_hook: false,
        skill: true,
        obsolete_justfile: false,
    };
    assert_eq!(
        init::write_install_record(&dir, &install, Version::current()).expect("record"),
        Outcome::Changed
    );
    let text = read(&dir.join(".config.toml"));
    assert!(text.starts_with("# keep\n"));
    let config = Config::parse(&text, "config").expect("valid");
    assert_eq!(config.min_version.as_deref(), Some("0.0.9"));
    assert_eq!(config.install, Some(install.clone()));
    assert_eq!(
        init::write_install_record(&dir, &install, Version::current()).expect("again"),
        Outcome::AlreadyUpToDate
    );
}

fn pointer_args(dir: &str) -> InitArgs {
    InitArgs {
        yes: true,
        dir: Some(Utf8PathBuf::from(dir)),
        no_git_hook: true,
        no_claude_hook: true,
        no_skill: true,
        ..InitArgs::default()
    }
}

fn usage(result: Result<init::Report, Error>) -> (String, Option<String>) {
    match result {
        Err(Error::Usage { message, help }) => (message, help),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

#[tokio::test]
async fn init_refuses_a_directory_the_existing_pointer_would_hide() {
    let fixture = fixture();
    let root = &fixture.root;
    run_init(root, &pointer_args("docs/todo"))
        .await
        .expect("first init");
    let pointer = root.join(".backlog.toml");
    assert_eq!(read(&pointer), "dir = \"docs/todo\"\n");

    let help = "use --dir docs/todo to keep that backlog, or edit or delete .backlog.toml first";
    assert_eq!(
        usage(run_init(root, &pointer_args("elsewhere")).await),
        (
            ".backlog.toml already points to \"docs/todo\", so a backlog in \"elsewhere\" would never be found"
                .to_owned(),
            Some(help.to_owned())
        )
    );
    assert_eq!(
        usage(run_init(root, &pointer_args("backlog")).await),
        (
            ".backlog.toml already points to \"docs/todo\", so a backlog in \"backlog\" would never be found"
                .to_owned(),
            Some(help.to_owned())
        )
    );
    assert_eq!(read(&pointer), "dir = \"docs/todo\"\n");
    assert!(!root.join("elsewhere").exists());
    assert!(!root.join("backlog").exists());

    let again = run_init(root, &pointer_args("docs/todo"))
        .await
        .expect("same values");
    assert!(!again.applied);
    assert_eq!(read(&pointer), "dir = \"docs/todo\"\n");
}

fn write_settings(fixture: &Fixture, settings: &Value) -> Utf8PathBuf {
    let path = fixture.root.join(".claude/settings.json");
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, serde_json::to_string_pretty(settings).expect("json")).expect("write");
    path
}

fn read_json(path: &Utf8Path) -> Value {
    serde_json::from_str(&read(path)).expect("json")
}

#[test]
fn a_fresh_install_matches_every_tool_before_a_tool_call() {
    let fixture = fixture();
    let settings = fixture.root.join(".claude/settings.json");
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("merge"),
        Outcome::Changed
    );
    let json = read_json(&settings);
    assert_eq!(
        json["hooks"],
        serde_json::json!({
            "PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": claude::PRE_COMMAND}]}],
            "PostToolUse": [{"matcher": ".*", "hooks": [{"type": "command", "command": claude::POST_COMMAND}]}],
        })
    );
}

#[test]
fn a_stale_pre_hook_matcher_is_updated_in_place_and_nothing_else_moves() {
    let fixture = fixture();
    let before = serde_json::json!({
        "model": "opus",
        "hooks": {
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "other-tool"}]},
                {"matcher": "Edit|Write|MultiEdit|NotebookEdit|mcp__plugin_serena_serena__.*|Bash",
                 "hooks": [{"type": "command", "command": claude::PRE_COMMAND}]},
                {"matcher": "Read", "hooks": [{"type": "command", "command": "reader"}]}
            ],
            "PostToolUse": [{"matcher": ".*", "hooks": [{"type": "command", "command": claude::POST_COMMAND}]}],
            "Stop": [{"hooks": [{"type": "command", "command": "notify"}]}]
        },
        "permissions": {"allow": ["Bash(ls)"]}
    });
    let settings = write_settings(&fixture, &before);
    assert_eq!(
        init::plan_claude_hooks(&settings, false)
            .expect("plan")
            .outcome(),
        Outcome::Changed
    );
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("merge"),
        Outcome::Changed
    );
    let mut expected = before.clone();
    expected["hooks"]["PreToolUse"][1]["matcher"] = Value::String("*".to_owned());
    assert_eq!(read_json(&settings), expected);
    let formatted = read(&settings);
    assert_eq!(
        init::plan_claude_hooks(&settings, false)
            .expect("plan")
            .outcome(),
        Outcome::AlreadyUpToDate
    );
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("again"),
        Outcome::AlreadyUpToDate
    );
    assert_eq!(read(&settings), formatted);
}

#[test]
fn a_stale_matcher_shared_with_a_users_own_hook_moves_only_our_entry() {
    let fixture = fixture();
    let before = serde_json::json!({"hooks": {
        "PreToolUse": [{"matcher": "Bash", "hooks": [
            {"type": "command", "command": "other-tool"},
            {"type": "command", "command": claude::PRE_COMMAND}
        ]}],
        "PostToolUse": [{"matcher": ".*", "hooks": [{"type": "command", "command": claude::POST_COMMAND}]}]
    }});
    let settings = write_settings(&fixture, &before);
    init::merge_claude_hooks(&settings, false).expect("merge");
    assert_eq!(
        read_json(&settings)["hooks"]["PreToolUse"],
        serde_json::json!([
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "other-tool"}]},
            {"matcher": "*", "hooks": [{"type": "command", "command": claude::PRE_COMMAND}]}
        ])
    );
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("again"),
        Outcome::AlreadyUpToDate
    );
}

#[test]
fn a_group_without_a_matcher_gets_ours() {
    let fixture = fixture();
    let before = serde_json::json!({"hooks": {
        "PreToolUse": [{"hooks": [{"type": "command", "command": claude::PRE_COMMAND}]}],
        "PostToolUse": [{"matcher": ".*", "hooks": [{"type": "command", "command": claude::POST_COMMAND}]}]
    }});
    let settings = write_settings(&fixture, &before);
    assert_eq!(
        init::merge_claude_hooks(&settings, false).expect("merge"),
        Outcome::Changed
    );
    assert_eq!(
        read_json(&settings)["hooks"]["PreToolUse"],
        serde_json::json!([{"matcher": "*", "hooks": [{"type": "command", "command": claude::PRE_COMMAND}]}])
    );
}

#[test]
fn removing_legacy_hooks_and_refreshing_the_matcher_happen_together() {
    let fixture = fixture();
    let before = serde_json::json!({"hooks": {
        "PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "nu --stdin \"$CLAUDE_PROJECT_DIR/tools/backlog-nu/hooks/claude.nu\" pre"}]},
            {"matcher": "Bash", "hooks": [{"type": "command", "command": claude::PRE_COMMAND}]}
        ],
        "PostToolUse": [{"matcher": ".*", "hooks": [{"type": "command", "command": claude::POST_COMMAND}]}]
    }});
    let settings = write_settings(&fixture, &before);
    init::merge_claude_hooks(&settings, true).expect("merge");
    assert_eq!(
        read_json(&settings)["hooks"]["PreToolUse"],
        serde_json::json!([{"matcher": "*", "hooks": [{"type": "command", "command": claude::PRE_COMMAND}]}])
    );
}
