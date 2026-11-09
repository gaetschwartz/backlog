use std::path::Path;
use std::process::{Command, Output};

use backlog::entry::{CommitSha, EntryId, Location};
use backlog::schema::v1::EntryV1;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const CONFIG_V1: &str = "areas = [\"ingest\", \"ui\"]\n";
const CONFIG_V2: &str = "schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n";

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

    fn bytes(&self, id: &str) -> Vec<u8> {
        std::fs::read(self.file(id)).expect("read")
    }

    fn v1(&self, id: &str, area: &str, note: &str) -> String {
        let sealed = EntryV1 {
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
        let seal = sealed.compute_seal();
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

#[test]
fn a_v1_entry_reads_as_latest_and_reads_never_write() {
    let f = fixture(CONFIG_V1);
    f.v1("aaaaaa", "ingest", "old entry");
    let before = f.bytes("aaaaaa");
    let listed = json(f.path(), &["list", "-r"]);
    assert_eq!(listed[0]["schema"], 2);
    assert_eq!(listed[0]["tags"], serde_json::json!(["ingest"]));
    assert_eq!(listed[0]["status"], "open");
    ok(f.path(), &["show", "aaaaaa"]);
    ok(f.path(), &["search", "old"]);
    let checked = ok(f.path(), &["check"]);
    assert_eq!(
        checked,
        "warning: .config.toml: config on schema 1, run `backlog migrate`\nwarning: schema: 1 entries on schema 1, run `backlog migrate`\n0 errors, 2 warnings\n"
    );
    assert_eq!(f.bytes("aaaaaa"), before);
}

#[test]
fn a_tampered_v1_entry_is_still_detected_by_the_v1_seal() {
    let f = fixture(CONFIG_V1);
    let text = f.v1("aaaaaa", "ingest", "old entry");
    std::fs::write(
        f.file("aaaaaa"),
        text.replace("old entry", "edited by hand"),
    )
    .expect("write");
    let check = run(f.path(), &["check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("seal: does not match"));
    assert_eq!(
        run(f.path(), &["edit", "aaaaaa", "--note", "x"])
            .status
            .code(),
        Some(1)
    );
}

#[test]
fn a_mutation_upgrades_only_the_touched_file() {
    let f = fixture(CONFIG_V2);
    f.v1("aaaaaa", "ingest", "first");
    f.v1("bbbbbb", "ui", "second");
    let untouched = f.bytes("bbbbbb");
    ok(f.path(), &["edit", "aaaaaa", "--priority", "1"]);
    let upgraded = std::fs::read_to_string(f.file("aaaaaa")).expect("read");
    assert!(upgraded.starts_with("schema = 2\n"));
    assert!(upgraded.contains("tags = [\"ingest\"]"));
    assert!(upgraded.contains("status = \"open\""));
    assert!(!upgraded.contains("area"));
    assert_eq!(f.bytes("bbbbbb"), untouched);
    let created = ok(
        f.path(),
        &[
            "create",
            "--tags",
            "ui",
            "--priority",
            "3",
            "third",
            "src/a.rs",
        ],
    );
    assert_eq!(created.trim().len(), 6);
    let listed = json(f.path(), &["list", "-r"]);
    assert_eq!(listed.as_array().map(Vec::len), Some(3));
    assert_eq!(
        ok(f.path(), &["check"]),
        "warning: schema: 1 entries on schema 1, run `backlog migrate`\n0 errors, 1 warnings\n"
    );
}

#[test]
fn resolving_a_v1_entry_rewrites_it_as_schema_2() {
    let f = fixture(CONFIG_V2);
    f.v1("aaaaaa", "ingest", "first");
    ok(f.path(), &["resolve", "aaaaaa", "--note", "done"]);
    let written = std::fs::read_to_string(f.file("aaaaaa")).expect("read");
    assert!(written.starts_with("schema = 2\n"));
    assert!(!written.contains("area"));
    let listed = json(f.path(), &["list", "--resolved", "-r"]);
    assert_eq!(listed[0]["status"], "resolved");
    assert_eq!(listed[0]["resolution"], "done");
    assert_eq!(listed[0]["tags"], serde_json::json!(["ingest"]));
    assert_eq!(ok(f.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn adopt_writes_the_latest_schema() {
    let f = fixture(CONFIG_V2);
    let text = f.v1("aaaaaa", "ingest", "first");
    std::fs::write(f.file("aaaaaa"), text.replace("first", "hand edited")).expect("write");
    ok(f.path(), &["edit", "aaaaaa", "--adopt"]);
    let adopted = std::fs::read_to_string(f.file("aaaaaa")).expect("read");
    assert!(adopted.starts_with("schema = 2\n"));
    assert_eq!(ok(f.path(), &["check"]), "0 errors, 0 warnings\n");
}

#[test]
fn a_schema_newer_than_the_binary_is_refused() {
    let f = fixture(CONFIG_V2);
    let text = f.v1("aaaaaa", "ingest", "first");
    std::fs::write(f.file("aaaaaa"), text.replace("schema = 1", "schema = 9")).expect("write");
    let check = run(f.path(), &["check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("backlog self update"));
}

#[test]
fn tags_are_filtered_searched_and_validated() {
    let f = fixture(CONFIG_V2);
    let id = |tags: &str, note: &str| {
        ok(
            f.path(),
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
    let a = id("ingest", "alpha");
    let b = id("ui,ingest", "beta");
    let listed = json(f.path(), &["list", "--tag", "ui", "-r"]);
    assert_eq!(listed.as_array().map(Vec::len), Some(1));
    assert_eq!(listed[0]["id"], b.as_str());
    assert_eq!(listed[0]["tags"], serde_json::json!(["ingest", "ui"]));
    let both = json(f.path(), &["list", "--tag", "ui,ingest", "-r"]);
    assert_eq!(both.as_array().map(Vec::len), Some(2));
    let found = json(f.path(), &["search", "ingest", "-r"]);
    assert_eq!(found.as_array().map(Vec::len), Some(2));
    ok(f.path(), &["edit", &a, "--tags", "UI"]);
    assert_eq!(
        json(f.path(), &["list", "--tag", "ui", "-r"])
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    let missing = run(f.path(), &["create", "--priority", "2", "x", "src/a.rs"]);
    assert_eq!(missing.status.code(), Some(1));
    let unknown = run(
        f.path(),
        &[
            "create",
            "--tags",
            "nope",
            "--priority",
            "2",
            "x",
            "src/a.rs",
        ],
    );
    assert_eq!(unknown.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("nope is not in the configured tags")
    );
    let bad = run(f.path(), &["edit", &a, "--tags", "Bad Tag"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(run(f.path(), &["list", "--area", "ui"]).status.code() != Some(0));
}

#[test]
fn the_tags_command_prints_the_vocabulary() {
    let f = fixture(
        "schema = 2\ntags_required = 1\n[tags]\nbug = \"Behaviour that contradicts the intent\"\n[tags.ingest]\ndescription = \"IMAP intake\"\nglobs = [\"crates/mail/**\"]\nout_of_scope = \"deny\"\n",
    );
    assert_eq!(
        ok(f.path(), &["tags"]),
        "bug  Behaviour that contradicts the intent\ningest  IMAP intake  [globs: crates/mail/**; out of scope: deny]\ntags required per entry: 1\n"
    );
    let raw = json(f.path(), &["tags", "-r"]);
    assert_eq!(raw["closed"], true);
    assert_eq!(raw["tags"][1]["name"], "ingest");
    assert_eq!(raw["tags"][1]["out_of_scope"], "deny");
    assert_eq!(raw["tags"][0]["out_of_scope"], "warn");
    let free = fixture("schema = 2\n");
    assert_eq!(json(free.path(), &["tags", "-r"])["closed"], false);
}
