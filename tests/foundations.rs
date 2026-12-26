use std::path::Path;
use std::process::{Command, Output, Stdio};

use backlog::config::Config;
use backlog::dir::{self, PointerError};
use backlog::entry::{EntryId, Location};
use backlog::error::Error;
use backlog::ids::resolve_in;
use backlog::pathspec::lexical;
use backlog::store::{parse_entry, render_entry};
use camino::Utf8Path;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const NOT_FOUND: &str =
    "not found at HEAD (paths are relative to the repository root, or to the current directory)";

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

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "backlog {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn repo_with(config: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src/sub")).expect("mkdir");
    std::fs::write(dir.path().join("src/a.rs"), "one\ntwo\nthree\n").expect("write");
    std::fs::write(dir.path().join("src/sub/m.rs"), "x\n").expect("write");
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(dir.path().join("backlog/.config.toml"), config).expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn repo() -> TempDir {
    repo_with("schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n")
}

fn line(id: &str, priority: u8, note: &str) -> String {
    format!("`{id}` (P{priority}) {note}")
}

fn create(dir: &Path, note: &str) -> String {
    ok(
        dir,
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            note,
            "src/a.rs:1-2",
        ],
    )
    .trim()
    .to_owned()
}

fn entry_text(dir: &Path, id: &str) -> String {
    std::fs::read_to_string(dir.join(format!("backlog/{id}.toml"))).expect("read")
}

fn copy_entry_as(dir: &Path, id: &str, new_id: &str) {
    let mut entry = parse_entry(&entry_text(dir, id)).expect("parse");
    entry.id = EntryId::new(new_id);
    std::fs::write(
        dir.join(format!("backlog/{new_id}.toml")),
        render_entry(&entry.sealed()).expect("render"),
    )
    .expect("write");
}

fn rewrite_entry(dir: &Path, id: &str, change: impl FnOnce(&mut backlog::schema::Entry)) {
    let mut entry = parse_entry(&entry_text(dir, id)).expect("parse");
    change(&mut entry);
    std::fs::write(
        dir.join(format!("backlog/{id}.toml")),
        render_entry(&entry.sealed()).expect("render"),
    )
    .expect("write");
}

fn pin_refs(dir: &Path) -> String {
    git(
        dir,
        &["for-each-ref", "--format=%(refname)", "refs/backlog/"],
    )
}

fn utf8(path: &Path) -> &Utf8Path {
    Utf8Path::from_path(path).expect("utf8")
}

#[test]
fn no_backlog_inside_a_repository_names_the_directory_and_the_fix() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    for args in [
        vec!["list"],
        vec!["search", "x"],
        vec!["show", "abcdef"],
        vec!["tags"],
        vec!["check"],
        vec!["rm", "abcdef"],
    ] {
        let out = run(dir.path(), &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(stdout(&out), "");
        assert_eq!(
            stderr(&out),
            format!(
                "error: no backlog found from {} (looked for backlog/.config.toml or .backlog.toml upward)\n  help: run backlog init in the repository root\n",
                dir.path().canonicalize().expect("canonical").display()
            ),
            "{args:?}"
        );
    }
}

#[test]
fn no_backlog_outside_a_repository_says_so() {
    let dir = TempDir::new().expect("tempdir");
    let out = run(dir.path(), &["list"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "error: no backlog found from {} (looked for backlog/.config.toml or .backlog.toml upward; not inside a git repository)\n  help: run backlog init in the repository root\n",
            dir.path().canonicalize().expect("canonical").display()
        )
    );
}

fn hook_run(dir: &Path, hook: &str) -> Output {
    let payload = format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"ls\"}},\"cwd\":{:?}}}",
        dir.to_string_lossy()
    );
    let mut child = Command::new(BIN)
        .current_dir(dir)
        .args(["hook", hook])
        .env_remove("BACKLOG_PATH")
        .env_remove("CLAUDE_PROJECT_DIR")
        .env("TMPDIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawns");
    std::io::Write::write_all(&mut child.stdin.take().expect("stdin"), payload.as_bytes())
        .expect("writes");
    child.wait_with_output().expect("waits")
}

#[test]
fn the_hooks_stay_silent_without_a_backlog() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    for hook in ["pre", "post"] {
        let out = hook_run(dir.path(), hook);
        assert_eq!(out.status.code(), Some(0), "{hook}");
        assert_eq!(stderr(&out), "", "{hook}");
    }
}

#[test]
fn prefixes_and_case_resolve_once_to_the_canonical_id() {
    let dir = repo();
    let id = create(dir.path(), "first");
    let upper = id.to_uppercase();
    assert_eq!(
        ok(dir.path(), &["resolve", &upper[..4]]),
        format!("resolved {}\n", line(&id, 2, "first"))
    );
    assert_eq!(
        ok(dir.path(), &["reopen", &upper]),
        format!("reopened {}\n", line(&id, 2, "first"))
    );
    assert_eq!(
        ok(dir.path(), &["edit", &upper[..3], "--priority", "4"]),
        format!("edited {}\n", line(&id, 4, "first"))
    );
    let other = create(dir.path(), "second");
    assert_eq!(
        ok(dir.path(), &["edit", &other, "--blocked-by", &upper[..5]]),
        format!("edited {}\n", line(&other, 2, "second"))
    );
    let shown: serde_json::Value =
        serde_json::from_str(&ok(dir.path(), &["show", &other, "-r"])).expect("json");
    assert_eq!(shown["blocked_by"], serde_json::json!([id]));
    assert_eq!(
        ok(dir.path(), &["rm", &other.to_uppercase()]),
        format!("removed {}\n", line(&other, 2, "second"))
    );
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    assert_eq!(pin_refs(dir.path()), format!("refs/backlog/{id}/{head}"));
}

#[test]
fn ambiguous_and_short_prefixes_are_refused_before_anything_changes() {
    let dir = repo();
    let id = create(dir.path(), "first");
    let suffixes: Vec<String> = ["111", "222", "333"]
        .into_iter()
        .filter(|suffix| *suffix != &id[3..])
        .take(2)
        .map(str::to_owned)
        .collect();
    let first = format!("{}{}", &id[..3], suffixes[0]);
    let second = format!("{}{}", &id[..3], suffixes[1]);
    copy_entry_as(dir.path(), &id, &first);
    copy_entry_as(dir.path(), &id, &second);
    let prefix = &id[..3];
    let mut matching: Vec<String> = vec![id.clone(), first.clone(), second.clone()];
    matching.sort();
    let out = run(dir.path(), &["rm", prefix]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "error: {prefix} matches {}; give more characters\n",
            matching.join(", ")
        )
    );
    assert!(dir.path().join(format!("backlog/{id}.toml")).exists());
    let out = run(dir.path(), &["show", &id[..2]]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "error: {}: id prefixes need at least 3 characters\n",
            &id[..2]
        )
    );
    let out = run(dir.path(), &["show", "zzz"]);
    assert_eq!(stderr(&out), "error: unknown id zzz\n");
}

#[test]
fn ids_resolve_exact_then_case_insensitive_then_prefix() {
    let known: Vec<String> = ["legacy-1", "Legacy-2", "abc123", "abd456"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(resolve_in(&known, "legacy-1").expect("exact"), "legacy-1");
    assert_eq!(resolve_in(&known, "LEGACY-1").expect("folded"), "legacy-1");
    assert_eq!(resolve_in(&known, "legacy-2").expect("folded"), "Legacy-2");
    assert_eq!(resolve_in(&known, "abc").expect("prefix"), "abc123");
    assert!(matches!(
        resolve_in(&known, "ab"),
        Err(Error::IdPrefixTooShort { min: 3, .. })
    ));
    assert!(matches!(
        resolve_in(&known, "abz"),
        Err(Error::UnknownId { .. })
    ));
    assert!(matches!(
        resolve_in(&known, "leg"),
        Err(Error::AmbiguousId { .. })
    ));
    assert!(matches!(
        resolve_in(&known, "a b"),
        Err(Error::InvalidId { .. })
    ));
}

#[test]
fn search_joins_unquoted_words() {
    let dir = repo();
    let id = create(dir.path(), "off by one in the cursor");
    create(dir.path(), "something else");
    let found: serde_json::Value =
        serde_json::from_str(&ok(dir.path(), &["search", "off", "by", "one", "-r"])).expect("json");
    let found_ids: Vec<&str> = found
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    assert_eq!(found_ids, [id.as_str()]);
}

#[test]
fn locations_are_normalised_and_the_rewrite_is_reported() {
    let dir = repo();
    let out = run(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "note",
            "./src/a.rs:1",
            "src\\sub\\m.rs",
            "src/sub/../a.rs:2-3",
            "src/a.rs",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let id = stdout(&out).trim().to_owned();
    assert_eq!(
        stderr(&out),
        format!(
            "location: src/a.rs:1\nlocation: src/sub/m.rs\nlocation: src/a.rs:2-3\nrecorded {}\n",
            line(&id, 2, "note")
        )
    );
    let entry = parse_entry(&entry_text(dir.path(), &id)).expect("parse");
    let paths: Vec<String> = entry.locations.iter().map(Location::display).collect();
    assert_eq!(
        paths,
        ["src/a.rs:1", "src/sub/m.rs", "src/a.rs:2-3", "src/a.rs"]
    );
}

#[cfg(unix)]
#[test]
fn an_absolute_path_through_a_symlink_to_the_repository_is_accepted() {
    let dir = repo();
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let link = elsewhere.path().join("link");
    std::os::unix::fs::symlink(dir.path(), &link).expect("symlink");
    let spec = format!("{}:2", link.join("src/a.rs").display());
    let out = run(
        dir.path(),
        &["create", "--tags", "ingest", "--priority", "2", "n", &spec],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let id = stdout(&out).trim().to_owned();
    assert_eq!(
        stderr(&out),
        format!("location: src/a.rs:2\nrecorded {}\n", line(&id, 2, "n"))
    );
}

#[test]
fn absolute_and_cwd_relative_paths_are_accepted() {
    let dir = repo();
    let absolute = dir.path().join("src").join("a.rs");
    let spec = format!("{}:2", absolute.display());
    let out = run(
        dir.path(),
        &["create", "--tags", "ingest", "--priority", "2", "n", &spec],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let first = stdout(&out).trim().to_owned();
    assert_eq!(
        stderr(&out),
        format!("location: src/a.rs:2\nrecorded {}\n", line(&first, 2, "n"))
    );
    let out = run(
        &dir.path().join("src/sub"),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "m.rs:1",
            "../a.rs",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let second = stdout(&out).trim().to_owned();
    assert_eq!(
        stderr(&out),
        format!(
            "location: src/sub/m.rs:1\nlocation: src/a.rs\nnote: open entries already cite src/a.rs:2: {first} (P2) n\nrecorded {}\n",
            line(&second, 2, "n")
        )
    );
}

#[test]
fn a_missing_path_explains_the_base_and_suggests_a_case_fix() {
    let dir = repo();
    let out = run(
        dir.path(),
        &[
            "create",
            "--tags",
            "ingest",
            "--priority",
            "2",
            "n",
            "SRC/a.rs",
            "nope.rs",
            "src/a.rs:0",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "error: cannot create the entry\n  help: SRC/a.rs: {NOT_FOUND}; did you mean src/a.rs?\n  help: nope.rs: {NOT_FOUND}\n  help: src/a.rs:0: line numbers start at 1\n"
        )
    );
}

#[test]
fn filters_normalise_the_query_and_the_stored_locations() {
    let dir = repo();
    let id = create(dir.path(), "first");
    rewrite_entry(dir.path(), &id, |entry| {
        entry.locations = vec![Location::parse("./src\\a.rs:1")];
    });
    for args in [
        vec!["list", "--path", "src\\a.rs", "-r"],
        vec!["list", "--path", "./src/a.rs", "-r"],
        vec!["list", "--glob", "./src/*.rs", "-r"],
        vec!["list", "--glob", "src\\*.rs", "-r"],
    ] {
        let found: serde_json::Value = serde_json::from_str(&ok(dir.path(), &args)).expect("json");
        assert_eq!(found.as_array().map(Vec::len), Some(1), "{args:?}");
    }
    let of = ok(dir.path(), &["tags", "--of", ".\\src\\a.rs:1"]);
    assert_eq!(of, "src/a.rs:1  -\ninferred: -\n");
}

#[test]
fn lexical_normalisation_covers_the_shapes_users_type() {
    assert_eq!(lexical("./src/lib.rs"), "src/lib.rs");
    assert_eq!(lexical("a/../x"), "x");
    assert_eq!(lexical("src\\lib.rs"), "src/lib.rs");
    assert_eq!(lexical("src/"), "src/");
    assert_eq!(lexical("../x"), "../x");
}

#[test]
fn a_newer_min_version_stops_every_command_but_the_hooks() {
    let dir = repo_with("schema = 2\nmin_version = \"99.0.0\"\n");
    for args in [
        vec!["list"],
        vec!["show", "abcdef"],
        vec!["search", "x"],
        vec!["locate", "abcdef"],
        vec!["rm", "abcdef"],
        vec!["gc-refs"],
        vec!["repair-refs"],
        vec!["tags"],
        vec!["check"],
    ] {
        let out = run(dir.path(), &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(
            stderr(&out).lines().next(),
            Some(
                format!(
                    "error: this repository requires backlog 99.0.0 or later, this is {}",
                    backlog::version::CURRENT
                )
                .as_str()
            ),
            "{args:?}"
        );
    }
    std::fs::write(dir.path().join("backlog/x.toml"), "schema = 2\n").expect("write");
    git(dir.path(), &["add", "-A"]);
    let hook = run(dir.path(), &["hook", "pre-commit", "backlog"]);
    assert_eq!(hook.status.code(), Some(0));
    assert_eq!(
        stderr(&hook),
        format!(
            "backlog: this repository requires backlog 99.0.0 or later (found {}); the backlog check is skipped. Run `backlog self update`.\n",
            backlog::version::CURRENT
        )
    );
}

#[test]
fn the_claude_hooks_fail_open_and_say_to_update() {
    let dir = repo_with(
        "schema = 2
min_version = \"99.0.0\"
",
    );
    let out = hook_run(dir.path(), "pre");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        stderr(&out),
        format!(
            "backlog: this repository requires backlog 99.0.0 or later (found {}); the backlog hook is skipped. Run `backlog self update`.
",
            backlog::version::CURRENT
        )
    );
}

#[test]
fn an_entry_on_a_newer_schema_fails_the_listing() {
    let dir = repo();
    create(dir.path(), "first");
    std::fs::write(dir.path().join("backlog/ffffff.toml"), "schema = 3\n").expect("write");
    let out = run(dir.path(), &["list"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: skipped 1 file(s) that are not usable entries: ffffff.toml\n  help: run `check` for details\n  help: run `backlog self update`\n"
    );
}

#[test]
fn a_tag_that_left_the_vocabulary_is_a_warning_and_changes_still_work() {
    let dir = repo();
    let id = ok(
        dir.path(),
        &["create", "--tags", "ui", "--priority", "2", "n", "src/a.rs"],
    )
    .trim()
    .to_owned();
    std::fs::write(
        dir.path().join("backlog/.config.toml"),
        "schema = 2\ntags_required = 1\ntags = [\"ingest\"]\n",
    )
    .expect("write");
    assert_eq!(
        ok(dir.path(), &["check"]),
        format!(
            "warning: .config.toml: tag \"ui\" is no longer in the configured tags (1 entry: {id}); restore it in .config.toml or run backlog tags rename ui <new>\n0 errors, 1 warnings\n"
        )
    );
    assert_eq!(
        ok(dir.path(), &["edit", &id, "--priority", "3"]),
        format!("edited {}\n", line(&id, 3, "n"))
    );
    assert_eq!(
        ok(dir.path(), &["edit", &id, "--note", "again"]),
        format!("edited {}\n", line(&id, 3, "again"))
    );
    assert_eq!(
        ok(dir.path(), &["edit", &id, "--tags", "ui"]),
        format!("edited {}\n", line(&id, 3, "again"))
    );
    assert_eq!(
        ok(dir.path(), &["resolve", &id]),
        format!("resolved {}\n", line(&id, 3, "again"))
    );
    assert_eq!(
        ok(dir.path(), &["reopen", &id]),
        format!("reopened {}\n", line(&id, 3, "again"))
    );
    let out = run(dir.path(), &["edit", &id, "--tags", "ui,ghost"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: cannot edit the entry\n  help: tags: ghost is not in the configured tags\n"
    );
    let out = run(
        dir.path(),
        &["create", "--tags", "ui", "--priority", "2", "n", "src/a.rs"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: cannot create the entry\n  help: tags: ui is not in the configured tags\n"
    );
}

#[test]
fn dropping_below_tags_required_stays_an_error() {
    let dir = repo();
    let id = create(dir.path(), "first");
    let out = run(dir.path(), &["edit", &id, "--tags", ""]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: cannot edit the entry
  help: tags: at least 1 required, got 0
"
    );
}

#[test]
fn init_with_a_custom_directory_writes_a_pointer_that_every_command_follows() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    std::fs::write(dir.path().join("src/a.rs"), "one\n").expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    let args = [
        "init",
        "-y",
        "--dir",
        "docs/todo",
        "--no-git-hook",
        "--no-claude-hook",
        "--no-skill",
    ];
    ok(dir.path(), &args);
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".backlog.toml")).expect("pointer"),
        "dir = \"docs/todo\"\n"
    );
    let config = std::fs::read_to_string(dir.path().join("docs/todo/.config.toml")).expect("cfg");
    assert_eq!(
        Config::parse(&config, "config").expect("valid").min_version,
        Some(backlog::version::CURRENT.to_owned())
    );
    let again = ok(dir.path(), &args);
    assert_eq!(
        again.lines().last(),
        Some("-- everything is already up to date")
    );
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "backlog"]);
    let id = ok(
        &dir.path().join("src"),
        &["create", "--priority", "2", "note", "a.rs"],
    )
    .trim()
    .to_owned();
    assert!(dir.path().join(format!("docs/todo/{id}.toml")).exists());
    assert_eq!(ok(&dir.path().join("src"), &["list"]).lines().count(), 2);
    assert_eq!(
        ok(dir.path(), &["check"]).lines().last(),
        Some("0 errors, 0 warnings")
    );
}

#[test]
fn init_with_the_default_directory_writes_no_pointer() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    ok(
        dir.path(),
        &[
            "init",
            "-y",
            "--no-git-hook",
            "--no-claude-hook",
            "--no-skill",
        ],
    );
    assert!(!dir.path().join(".backlog.toml").exists());
}

#[test]
fn init_refuses_a_second_backlog_next_to_the_default_one() {
    let dir = repo();
    let out = run(
        dir.path(),
        &[
            "init",
            "-y",
            "--dir",
            "docs/todo",
            "--no-git-hook",
            "--no-claude-hook",
            "--no-skill",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        "error: backlog/.config.toml already exists; --dir docs/todo would create a second backlog
  help: drop --dir to keep using it, or move it away first
"
    );
    assert!(!dir.path().join(".backlog.toml").exists());
}

#[test]
fn pointer_discovery_validates_the_target() {
    let dir = TempDir::new().expect("tempdir");
    let root = utf8(dir.path());
    let pointer = root.join(".backlog.toml");
    let sub = root.join("a/b");
    std::fs::create_dir_all(&sub).expect("mkdir");
    assert!(matches!(dir::find_upward(&sub), Ok(None)));

    std::fs::create_dir_all(root.join("docs/todo")).expect("mkdir");
    std::fs::write(root.join("docs/todo/.config.toml"), "schema = 2\n").expect("write");
    std::fs::write(&pointer, "dir = \"docs/todo\"\n").expect("write");
    assert_eq!(
        dir::find_upward(&sub).expect("found"),
        Some(root.join("docs/todo"))
    );
    assert_eq!(
        dir::discover_backlog_dir(&sub, None),
        Some(root.join("docs/todo"))
    );
    assert_eq!(
        dir::discover_backlog_dir(&sub, Some("elsewhere")),
        Some(sub.join("elsewhere"))
    );

    std::fs::write(&pointer, "dir = \"../out\"\n").expect("write");
    assert!(matches!(
        dir::find_upward(&sub),
        Err(PointerError::Escapes { .. })
    ));
    assert_eq!(dir::discover_backlog_dir(&sub, None), None);
    std::fs::write(&pointer, "dir = \"/etc\"\n").expect("write");
    assert!(matches!(
        dir::find_upward(&sub),
        Err(PointerError::Absolute { .. })
    ));
    std::fs::write(&pointer, "dir = \"docs/none\"\n").expect("write");
    assert!(matches!(
        dir::find_upward(&sub),
        Err(PointerError::MissingConfig { .. })
    ));
    std::fs::write(&pointer, "dir = 4\n").expect("write");
    assert!(matches!(
        dir::find_upward(&sub),
        Err(PointerError::Unparsable { .. })
    ));
}

#[test]
fn the_pointer_wins_over_the_default_directory_at_the_same_level() {
    let dir = TempDir::new().expect("tempdir");
    let root = utf8(dir.path());
    for name in ["backlog", "other"] {
        std::fs::create_dir_all(root.join(name)).expect("mkdir");
        std::fs::write(root.join(name).join(".config.toml"), "schema = 2\n").expect("write");
    }
    assert_eq!(
        dir::find_upward(root).expect("found"),
        Some(root.join("backlog"))
    );
    std::fs::write(root.join(".backlog.toml"), "dir = \"other\"\n").expect("write");
    assert_eq!(
        dir::find_upward(root).expect("found"),
        Some(root.join("other"))
    );
}

#[test]
fn writing_a_pointer_raises_a_lower_min_version_to_the_current_one() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("docs/todo")).expect("mkdir");
    std::fs::write(
        dir.path().join("docs/todo/.config.toml"),
        "schema = 2\nmin_version = \"0.0.1\"\n",
    )
    .expect("write");
    ok(
        dir.path(),
        &[
            "init",
            "-y",
            "--dir",
            "docs/todo",
            "--no-git-hook",
            "--no-claude-hook",
            "--no-skill",
        ],
    );
    let config = std::fs::read_to_string(dir.path().join("docs/todo/.config.toml")).expect("cfg");
    assert_eq!(
        Config::parse(&config, "config").expect("valid").min_version,
        Some(backlog::version::CURRENT.to_owned())
    );
}

#[test]
fn filters_and_tags_of_accept_current_directory_relative_paths() {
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
            "src/sub/m.rs",
        ],
    )
    .trim()
    .to_owned();
    let sub = dir.path().join("src/sub");
    for args in [
        vec!["list", "--glob", "m.rs", "-r"],
        vec!["list", "--path", "m.rs", "-r"],
        vec!["list", "--glob", "../sub/*.rs", "-r"],
    ] {
        let found: serde_json::Value = serde_json::from_str(&ok(&sub, &args)).expect("json");
        assert_eq!(found[0]["id"], id.as_str(), "{args:?}");
        assert_eq!(found.as_array().map(Vec::len), Some(1), "{args:?}");
    }
    assert_eq!(
        ok(&sub, &["tags", "--of", "m.rs"]),
        "src/sub/m.rs  -\ninferred: -\n"
    );
}

#[test]
fn a_retired_tag_is_one_warning_naming_every_entry_that_carries_it() {
    let dir = repo_with("schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\", \"web\"]\n");
    let tagged = |tags: &str, note: &str| {
        ok(
            dir.path(),
            &[
                "create",
                "--tags",
                tags,
                "--priority",
                "2",
                note,
                "src/a.rs",
            ],
        )
        .trim()
        .to_owned()
    };
    let first = tagged("ui", "first");
    let second = tagged("ui,ingest", "second");
    let third = tagged("web", "third");
    std::fs::write(
        dir.path().join("backlog/.config.toml"),
        "schema = 2\ntags_required = 1\ntags = [\"ingest\"]\n",
    )
    .expect("write");
    let mut ui = [first, second];
    ui.sort();
    assert_eq!(
        ok(dir.path(), &["check"]),
        format!(
            "warning: .config.toml: tag \"ui\" is no longer in the configured tags (2 entries: {}, {}); restore it in .config.toml or run backlog tags rename ui <new>\nwarning: .config.toml: tag \"web\" is no longer in the configured tags (1 entry: {third}); restore it in .config.toml or run backlog tags rename web <new>\n0 errors, 2 warnings\n",
            ui[0], ui[1]
        )
    );
}
