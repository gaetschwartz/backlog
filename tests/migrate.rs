use std::path::Path;
use std::process::{Command, Output};

use backlog::entry::{CommitSha, EntryId, Location};
use backlog::init::skill::{self, MANAGED_MARKER};
use backlog::schema::v1::EntryV1;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const CONFIG_V1: &str = "# project backlog\nareas = [\"Ingest\", \"ui\"] # the areas\n\n[install]\ngit_hook = true\nskill = true\n";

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
    assert!(out.status.success(), "git {args:?}");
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

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "backlog {args:?}: {}{}",
        stdout(&out),
        String::from_utf8_lossy(&out.stderr)
    );
    stdout(&out)
}

struct Fixture {
    dir: TempDir,
    head: String,
}

fn fixture(config: &str) -> Fixture {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    std::fs::write(dir.path().join("src/a.rs"), "one\ntwo\nthree\n").expect("write");
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(dir.path().join("backlog/.config.toml"), config).expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    Fixture { dir, head }
}

impl Fixture {
    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn file(&self, id: &str) -> std::path::PathBuf {
        self.path().join(format!("backlog/{id}.toml"))
    }

    fn text(&self, id: &str) -> String {
        std::fs::read_to_string(self.file(id)).expect("read")
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.path().join("backlog/.config.toml")).expect("read")
    }

    fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(self.path().join("backlog"))
            .expect("read dir")
            .map(|e| {
                let e = e.expect("entry");
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).expect("read"),
                )
            })
            .collect();
        files.sort();
        files
    }

    fn refs(&self) -> String {
        git(self.path(), &["for-each-ref", "refs/backlog"])
    }

    fn v1(&self, id: &str, area: &str, note: &str) -> String {
        let entry = EntryV1 {
            schema: 1,
            id: EntryId::new(id),
            added: "2026-10-08T08:00:00Z".parse().expect("timestamp"),
            added_at_commit: CommitSha::new(&self.head),
            area: area.to_owned(),
            priority: 2,
            note: note.to_owned(),
            blocked_by: Vec::new(),
            seal: String::new(),
            locations: vec![Location::parse("src/a.rs:1-2")],
        };
        let seal = entry.compute_seal();
        let text = format!(
            "schema = 1\nid = \"{id}\"\nadded = \"2026-10-08T08:00:00Z\"\nadded_at_commit = \"{}\"\narea = \"{area}\"\npriority = 2\nnote = \"{note}\"\nblocked_by = []\nseal = \"{seal}\"\n\n[[locations]]\npath = \"src/a.rs\"\nstart = 1\nend = 2\n",
            self.head
        );
        std::fs::write(self.file(id), &text).expect("write");
        git(
            self.path(),
            &[
                "update-ref",
                &format!("refs/backlog/{id}/{}", self.head),
                &self.head,
            ],
        );
        text
    }
}

fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&ok(dir, args)).expect("json")
}

fn lock_leftovers(f: &Fixture) -> Vec<String> {
    let locks = f.path().join(".git/backlog/locks");
    std::fs::read_dir(locks)
        .map(|read| {
            read.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn v1_repo() -> Fixture {
    let f = fixture(CONFIG_V1);
    f.v1("aaaaaa", "ingest", "first");
    f.v1("bbbbbb", "ui", "second");
    f.v1("cccccc", "ingest", "third");
    f
}

#[test]
fn a_v1_repo_migrates_to_a_clean_latest_repo() {
    let f = v1_repo();
    let refs_before = f.refs();
    let out = ok(f.path(), &["migrate"]);
    assert!(out.contains("entries: 3 to upgrade, 0 already current, 0 skipped"));
    for id in ["aaaaaa", "bbbbbb", "cccccc"] {
        assert!(f.text(id).starts_with("schema = 2\n"), "{id}");
        assert!(!f.text(id).contains("area"));
    }
    let version = backlog::version::CURRENT;
    assert_eq!(
        f.config(),
        format!(
            "schema = 2\n# project backlog\ntags = [\"ingest\", \"ui\"] # the areas\ntags_required = 1\nmin_version = \"{version}\"\n\n[install]\ngit_hook = true\nskill = true\n"
        )
    );
    assert_eq!(ok(f.path(), &["check"]), "0 errors, 0 warnings\n");
    assert_eq!(read(f.path(), SKILL), skill::SKILL.render());
    assert!(read(f.path(), ".git/hooks/pre-commit").contains("backlog managed pre-commit hook"));
    assert!(out.contains("skill: create .claude/skills/backlog/SKILL.md"));
    assert!(out.contains("git hook: create .git/hooks/pre-commit"));
    assert_eq!(f.refs(), refs_before);
    let listed = json(f.path(), &["list", "-r"]);
    assert_eq!(listed.as_array().map(Vec::len), Some(3));
}

#[test]
fn dry_run_prints_the_plan_and_writes_nothing() {
    let f = v1_repo();
    let before = f.snapshot();
    let out = ok(f.path(), &["migrate", "--dry-run"]);
    assert!(out.contains("config: schema 1 -> 2"));
    assert!(out.contains("entries: 3 to upgrade, 0 already current, 0 skipped"));
    assert!(out.contains("dry run: nothing was written"));
    assert_eq!(f.snapshot(), before);
    assert_eq!(lock_leftovers(&f), Vec::<String>::new());
    assert!(!f.path().join(".git/backlog").exists());
}

#[test]
fn a_second_run_changes_nothing_and_says_so() {
    let f = v1_repo();
    ok(f.path(), &["migrate"]);
    let after_first = f.snapshot();
    let out = ok(f.path(), &["migrate"]);
    assert!(out.contains("config: already on schema 2"));
    assert!(out.contains("entries: 0 to upgrade, 3 already current, 0 skipped"));
    assert!(out.contains("nothing to migrate"));
    assert_eq!(f.snapshot(), after_first);
}

#[test]
fn a_mixed_schema_directory_upgrades_only_the_old_entries() {
    let f = fixture("schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n");
    f.v1("aaaaaa", "ingest", "old");
    f.v1("bbbbbb", "ui", "old too");
    ok(f.path(), &["edit", "bbbbbb", "--priority", "1"]);
    let current = f.text("bbbbbb");
    let out = ok(f.path(), &["migrate"]);
    assert!(out.contains("entries: 1 to upgrade, 1 already current, 0 skipped"));
    assert_eq!(f.text("bbbbbb"), current);
    assert!(f.text("aaaaaa").starts_with("schema = 2\n"));
    assert_eq!(ok(f.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn a_tampered_entry_is_skipped_untouched_and_fails_the_run() {
    let f = v1_repo();
    let tampered = f.text("bbbbbb").replace("second", "edited by hand");
    std::fs::write(f.file("bbbbbb"), &tampered).expect("write");
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    let shown = stdout(&out);
    assert!(shown.contains("entries: 2 to upgrade, 0 already current, 1 skipped"));
    assert!(shown.contains("skipped bbbbbb.toml: seal:"));
    assert_eq!(f.text("bbbbbb"), tampered);
    assert!(f.text("aaaaaa").starts_with("schema = 2\n"));
    assert!(f.text("cccccc").starts_with("schema = 2\n"));
    ok(f.path(), &["edit", "bbbbbb", "--adopt"]);
    assert_eq!(ok(f.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn an_unparseable_entry_is_skipped_and_fails_the_run() {
    let f = v1_repo();
    std::fs::write(f.file("bbbbbb"), "this is not toml = = =\n").expect("write");
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).contains("skipped bbbbbb.toml:"));
    assert_eq!(f.text("bbbbbb"), "this is not toml = = =\n");
    assert!(f.text("aaaaaa").starts_with("schema = 2\n"));
}

#[test]
fn a_schema_newer_than_the_binary_is_refused_before_anything_is_written() {
    let f = v1_repo();
    let text = f.text("bbbbbb").replace("schema = 1", "schema = 9");
    std::fs::write(f.file("bbbbbb"), text).expect("write");
    let before = f.snapshot();
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("backlog self update"));
    assert_eq!(f.snapshot(), before);
}

#[test]
fn raw_output_reports_the_plan_as_json() {
    let f = v1_repo();
    let report = json(f.path(), &["migrate", "--dry-run", "-r"]);
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["config"]["from"], 1);
    assert_eq!(
        report["entries"]["upgraded"].as_array().map(Vec::len),
        Some(3)
    );
    let applied = json(f.path(), &["migrate", "-r"]);
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["entries"]["skipped"], serde_json::json!([]));
}

#[cfg(feature = "legacy-migrate")]
#[test]
fn a_nuon_repository_reaches_the_latest_schema_in_one_run() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let target = dir.path().join("backlog");
    std::fs::create_dir_all(&target).expect("mkdir");
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy");
    for entry in std::fs::read_dir(fixtures).expect("fixtures") {
        let entry = entry.expect("entry");
        std::fs::copy(entry.path(), target.join(entry.file_name())).expect("copy");
    }
    std::fs::write(dir.path().join("README.md"), "x\n").expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    let out = run(dir.path(), &["migrate"]);
    assert!(
        out.status.success(),
        "{}{}",
        stdout(&out),
        String::from_utf8_lossy(&out.stderr)
    );
    let config = std::fs::read_to_string(target.join(".config.toml")).expect("config");
    assert!(config.contains("schema = 2"));
    for stem in ["a1b2c3", "d4e5f6", "legacy-1"] {
        let text = std::fs::read_to_string(target.join(format!("{stem}.toml"))).expect("entry");
        assert!(text.starts_with("schema = 2\n"), "{stem}");
        assert!(!target.join(format!("{stem}.nuon")).exists());
    }
    let checked = stdout(&run(dir.path(), &["check"]));
    assert!(checked.ends_with("0 errors, 1 warnings\n"), "{checked}");
    assert!(!checked.contains("run `backlog migrate`"));
    let again = ok(dir.path(), &["migrate"]);
    assert!(again.contains("nothing to migrate"));
}

#[test]
fn entries_that_would_upgrade_to_invalid_tags_are_skipped_untouched() {
    let f = fixture(CONFIG_V1);
    f.v1("aaaaaa", "ingest", "valid");
    let spaced = f.v1("bbbbbb", "core ui", "two words");
    let empty = f.v1("cccccc", "", "no area");
    let unlisted = f.v1("dddddd", "ghost", "not in the vocabulary");
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    let shown = stdout(&out);
    assert!(shown.contains("entries: 1 to upgrade, 0 already current, 3 skipped"));
    assert!(shown.contains("skipped bbbbbb.toml: invalid after the upgrade"));
    assert!(shown.contains("skipped cccccc.toml: invalid after the upgrade"));
    assert!(shown.contains("skipped dddddd.toml: invalid after the upgrade"));
    assert!(shown.contains("tags: at least 1 required, got 0"));
    assert!(shown.contains("tags: ghost is not in the configured tags"));
    assert_eq!(f.text("bbbbbb"), spaced);
    assert_eq!(f.text("cccccc"), empty);
    assert_eq!(f.text("dddddd"), unlisted);
    assert!(f.text("aaaaaa").starts_with("schema = 2\n"));
}

#[test]
fn resolve_and_reopen_refuse_an_entry_that_is_invalid_under_the_config() {
    let f = fixture("schema = 2\ntags_required = 1\ntags = [\"ingest\"]\n");
    let spaced = f.v1("aaaaaa", "core ui", "two words");
    let out = run(f.path(), &["resolve", "aaaaaa"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(stderr.contains("backlog edit aaaaaa"), "{stderr}");
    assert_eq!(f.text("aaaaaa"), spaced);
}

#[test]
fn reopen_works_on_an_entry_whose_tag_left_the_vocabulary() {
    let f = fixture("schema = 2\ntags = [\"ingest\", \"ui\"]\n");
    ok(
        f.path(),
        &[
            "create",
            "--priority",
            "2",
            "--tags",
            "ui",
            "note",
            "src/a.rs",
        ],
    );
    let id = ok(f.path(), &["list", "-r"]);
    let id = serde_json::from_str::<serde_json::Value>(&id).expect("json")[0]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    ok(f.path(), &["resolve", &id]);
    std::fs::write(
        f.path().join("backlog/.config.toml"),
        "schema = 2\ntags = [\"ingest\"]\n",
    )
    .expect("write");
    assert_eq!(
        ok(f.path(), &["reopen", &id]),
        format!("reopened `{id}` (P2) note\n")
    );
    assert_eq!(
        ok(f.path(), &["check"]),
        format!(
            "warning: .config.toml: tag \"ui\" is no longer in the configured tags (1 entry: {id}); restore it in .config.toml or run backlog tags rename ui <new>\n0 errors, 1 warnings\n"
        )
    );
}

const SKILL: &str = ".claude/skills/backlog/SKILL.md";
const RULE: &str = ".claude/rules/backlog.md";
const SCHEMA_2: &str = "schema = 2\ntags_required = 0\n";

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn stale_skill() -> String {
    format!("{MANAGED_MARKER}\nstale\n")
}

fn files_repo(install: &str) -> Fixture {
    fixture(&format!("{SCHEMA_2}\n[install]\n{install}"))
}

fn stamps(root: &Path, rels: &[&str]) -> Vec<(Vec<u8>, std::time::SystemTime)> {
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

#[test]
fn migrate_updates_the_skill_and_creates_the_rule() {
    let f = files_repo(
        "skill = true
",
    );
    put(f.path(), SKILL, &stale_skill());
    let out = ok(f.path(), &["migrate"]);
    assert!(
        out.contains("skill: update .claude/skills/backlog/SKILL.md"),
        "{out}"
    );
    assert!(
        out.contains("skill: create .claude/rules/backlog.md"),
        "{out}"
    );
    assert!(out.contains("refreshed 2 managed file(s)"), "{out}");
    assert_eq!(read(f.path(), SKILL), skill::SKILL.render());
    assert_eq!(read(f.path(), RULE), skill::RULE.render());
    assert_eq!(
        ok(f.path(), &["check"]),
        "0 errors, 0 warnings
"
    );
}

#[test]
fn an_old_justfile_module_and_install_key_are_ignored() {
    let f = files_repo(
        "skill = false
justfile = true
",
    );
    put(
        f.path(),
        "backlog/backlog.Justfile",
        "list:
  backlog list
",
    );
    put(
        f.path(),
        "justfile",
        "mod backlog 'backlog/backlog.Justfile'
",
    );
    let before = stamps(
        f.path(),
        &[
            "backlog/backlog.Justfile",
            "justfile",
            "backlog/.config.toml",
        ],
    );
    let out = ok(f.path(), &["migrate"]);
    assert!(!out.contains("justfile"), "{out}");
    assert!(out.contains("nothing to migrate"), "{out}");
    assert_eq!(
        ok(f.path(), &["check"]),
        "0 errors, 0 warnings
"
    );
    assert_eq!(
        stamps(
            f.path(),
            &[
                "backlog/backlog.Justfile",
                "justfile",
                "backlog/.config.toml"
            ]
        ),
        before
    );
}

#[test]
fn a_foreign_skill_is_left_untouched_with_the_hint_and_exits_zero() {
    let f = files_repo("skill = true\n");
    put(f.path(), SKILL, "my own skill\n");
    put(f.path(), RULE, &skill::RULE.render());
    let out = ok(f.path(), &["migrate"]);
    assert!(
        out.contains("skill: left untouched .claude/skills/backlog/SKILL.md"),
        "{out}"
    );
    assert!(out.contains("backlog init --force-skill"), "{out}");
    assert_eq!(read(f.path(), SKILL), "my own skill\n");
    assert!(out.contains("nothing to migrate"), "{out}");
}

#[test]
fn features_recorded_off_are_not_touched() {
    let f = files_repo("skill = false\ngit_hook = false\n");
    put(f.path(), SKILL, &stale_skill());
    let out = ok(f.path(), &["migrate"]);
    assert!(!out.contains("skill:"), "{out}");
    assert!(out.contains("nothing to migrate"), "{out}");
    assert_eq!(read(f.path(), SKILL), stale_skill());
    assert!(!f.path().join(RULE).exists());
}

#[test]
fn dry_run_lists_the_files_and_writes_nothing() {
    let f = files_repo("skill = true\njustfile = true\n");
    put(f.path(), SKILL, &stale_skill());
    let rels = [SKILL, "backlog/.config.toml"];
    let before = stamps(f.path(), &rels);
    let out = ok(f.path(), &["migrate", "--dry-run"]);
    assert!(out.contains("skill: update"), "{out}");
    assert!(out.contains("dry run: nothing was written"), "{out}");
    assert_eq!(stamps(f.path(), &rels), before);
    assert!(!f.path().join(RULE).exists());
}

#[test]
fn a_second_run_after_refreshing_files_writes_nothing() {
    let f = files_repo("skill = true\n");
    put(f.path(), SKILL, &stale_skill());
    ok(f.path(), &["migrate"]);
    let rels = [SKILL, RULE, "backlog/.config.toml"];
    let before = stamps(f.path(), &rels);
    let out = ok(f.path(), &["migrate"]);
    assert!(out.contains("skill: up to date"), "{out}");
    assert!(out.contains("nothing to migrate"), "{out}");
    assert_eq!(stamps(f.path(), &rels), before);
}

#[test]
fn no_files_keeps_the_schema_only_behaviour() {
    let f = files_repo("skill = true\n");
    put(f.path(), SKILL, &stale_skill());
    let out = ok(f.path(), &["migrate", "--no-files"]);
    assert!(!out.contains("skill:"), "{out}");
    assert!(out.contains("nothing to migrate"), "{out}");
    assert_eq!(read(f.path(), SKILL), stale_skill());
    let report = json(f.path(), &["migrate", "--no-files", "-r"]);
    assert!(report.get("files").is_none());
}

#[test]
fn raw_output_has_a_files_section_with_per_feature_status() {
    let f = files_repo("skill = true\ngit_hook = true\n");
    put(f.path(), SKILL, "foreign\n");
    let report = json(f.path(), &["migrate", "--dry-run", "-r"]);
    assert_eq!(
        report["files"],
        serde_json::json!([
            {"feature": "skill", "status": "left_untouched", "path": SKILL,
             "note": "not managed by backlog; `backlog init --force-skill` replaces it"},
            {"feature": "skill", "status": "create", "path": RULE},
            {"feature": "git_hook", "status": "create", "path": ".git/hooks/pre-commit"},
        ])
    );
    put(f.path(), SKILL, &stale_skill());
    let report = json(f.path(), &["migrate", "--dry-run", "-r"]);
    assert_eq!(report["files"][0]["status"], "update");
}

#[test]
fn an_unmanaged_pre_commit_hook_is_left_untouched() {
    let f = files_repo("git_hook = true\n");
    put(f.path(), ".git/hooks/pre-commit", "#!/bin/sh\nexit 0\n");
    let out = ok(f.path(), &["migrate"]);
    assert!(
        out.contains("git hook: left untouched .git/hooks/pre-commit"),
        "{out}"
    );
    assert_eq!(
        read(f.path(), ".git/hooks/pre-commit"),
        "#!/bin/sh\nexit 0\n"
    );
    assert!(
        !f.path()
            .join(".git/hooks/pre-commit.before-backlog")
            .exists()
    );
}

#[test]
fn a_skipped_entry_still_refreshes_the_files_and_fails_the_run() {
    let f = fixture(&format!("{CONFIG_V1}justfile = false\n").replace("git_hook = true\n", ""));
    f.v1("aaaaaa", "ingest", "first");
    let tampered = f.text("aaaaaa").replace("first", "edited");
    std::fs::write(f.file("aaaaaa"), tampered).expect("write");
    put(f.path(), SKILL, &stale_skill());
    let out = run(f.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(f.path(), SKILL), skill::SKILL.render());
}

#[test]
fn check_warns_only_for_stale_managed_files() {
    let f = files_repo(
        "skill = true
",
    );
    let clean = ok(f.path(), &["check"]);
    assert_eq!(
        clean,
        "0 errors, 0 warnings
",
        "absent files are silent"
    );

    put(f.path(), SKILL, &stale_skill());
    put(f.path(), RULE, &stale_skill());
    let out = ok(f.path(), &["check"]);
    assert!(
        out.contains(
            "warning: skill: .claude/skills/backlog/SKILL.md is out of date, run `backlog migrate`"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "warning: skill: .claude/rules/backlog.md is out of date, run `backlog migrate`"
        ),
        "{out}"
    );
    assert!(
        out.ends_with(
            "0 errors, 2 warnings
"
        ),
        "{out}"
    );

    put(
        f.path(),
        SKILL,
        "foreign
",
    );
    assert!(ok(f.path(), &["check"]).ends_with(
        "0 errors, 1 warnings
"
    ));

    ok(f.path(), &["migrate", "--no-files"]);
    put(f.path(), SKILL, &skill::SKILL.render());
    put(f.path(), RULE, &skill::RULE.render());
    assert_eq!(
        ok(f.path(), &["check"]),
        "0 errors, 0 warnings
"
    );
}

#[test]
fn check_is_silent_for_features_recorded_off_and_never_writes() {
    let f = files_repo("skill = false\n");
    put(f.path(), SKILL, &stale_skill());
    let rels = [SKILL];
    let before = stamps(f.path(), &rels);
    assert_eq!(ok(f.path(), &["check"]), "0 errors, 0 warnings\n");
    assert_eq!(stamps(f.path(), &rels), before);
}

#[test]
fn migrate_without_a_backlog_names_what_it_looked_for() {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let out = run(dir.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "error: no backlog found from {} (looked for backlog/.config.toml or .backlog.toml upward)\n  help: run backlog init in the repository root\n",
            dir.path().canonicalize().expect("canonical").display()
        )
    );
}

#[test]
fn migrate_outside_a_repository_without_a_backlog_says_so() {
    let dir = TempDir::new().expect("tempdir");
    let out = run(dir.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "error: no backlog found from {} (looked for backlog/.config.toml or .backlog.toml upward; not inside a git repository)\n  help: run backlog init in the repository root\n",
            dir.path().canonicalize().expect("canonical").display()
        )
    );
}
