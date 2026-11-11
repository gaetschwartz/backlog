use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const CLEAN: &str = "0 errors, 0 warnings\n";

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

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

fn short(sha: &str) -> &str {
    &sha[..8]
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    write(dir, "src/a.rs", &numbered(10));
    write(dir, "src/b.rs", &numbered(10));
    write(dir, "backlog/.config.toml", "schema = 2\n");
    commit_all(dir, "init");
}

fn solo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    init_repo(dir.path());
    dir
}

struct World {
    tmp: TempDir,
}

impl World {
    fn origin(&self) -> PathBuf {
        self.tmp.path().join("origin.git")
    }

    fn author(&self) -> PathBuf {
        self.tmp.path().join("author")
    }

    fn clone_as(&self, name: &str) -> PathBuf {
        let target = self.tmp.path().join(name);
        git(
            self.tmp.path(),
            &[
                "clone",
                "-q",
                self.origin().to_str().expect("utf8"),
                target.to_str().expect("utf8"),
            ],
        );
        target
    }
}

fn world() -> World {
    let tmp = TempDir::new().expect("tempdir");
    let origin = tmp.path().join("origin.git");
    std::fs::create_dir_all(&origin).expect("mkdir");
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let author = tmp.path().join("author");
    std::fs::create_dir_all(&author).expect("mkdir");
    init_repo(&author);
    git(
        &author,
        &["remote", "add", "origin", origin.to_str().expect("utf8")],
    );
    git(&author, &["push", "-q", "-u", "origin", "main"]);
    World { tmp }
}

fn create(dir: &Path, locations: &[&str]) -> (String, Output) {
    let mut args = vec!["create", "--priority", "2", "note"];
    args.extend(locations);
    let out = run(dir, &args);
    assert!(out.status.success(), "{}", stderr(&out));
    (stdout(&out).trim().to_owned(), out)
}

fn line(id: &str) -> String {
    format!("`{id}` (P2) note")
}

fn pinned_commit(dir: &Path, id: &str) -> String {
    let text = std::fs::read_to_string(dir.join(format!("backlog/{id}.toml"))).expect("read");
    text.lines()
        .find_map(|line| line.strip_prefix("added_at_commit = "))
        .expect("added_at_commit")
        .trim_matches('"')
        .to_owned()
}

fn pin_ref_names(dir: &Path) -> Vec<String> {
    let text = git(
        dir,
        &["for-each-ref", "--format=%(refname)", "refs/backlog/"],
    );
    text.lines().map(str::to_owned).collect()
}

struct Squashed {
    world: World,
    id: String,
    pinned: String,
    squash: String,
}

fn squashed() -> Squashed {
    let world = world();
    let author = world.author();
    git(&author, &["checkout", "-q", "-b", "feature"]);
    write(&author, "src/a.rs", &format!("{}tail\n", numbered(10)));
    commit_all(&author, "feature work");
    let (id, _) = create(&author, &["src/a.rs:1-2"]);
    let pinned = pinned_commit(&author, &id);
    assert_eq!(pinned, head(&author));
    commit_all(&author, "feature entry");
    git(&author, &["checkout", "-q", "main"]);
    git(&author, &["merge", "-q", "--squash", "feature"]);
    let squash = commit_all(&author, "squash");
    git(&author, &["push", "-q", "origin", "main"]);
    Squashed {
        world,
        id,
        pinned,
        squash,
    }
}

#[test]
fn a_solo_repository_pins_head_silently_and_never_warns_about_remotes() {
    let dir = solo();
    let (id, created) = create(dir.path(), &["src/a.rs:1-2"]);
    assert_eq!(stderr(&created), format!("recorded {}\n", line(&id)));
    assert_eq!(pinned_commit(dir.path(), &id), head(dir.path()));
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
    assert_eq!(ok(dir.path(), &["repin"]), "nothing to repin\n");
}

#[test]
fn a_pin_on_a_remote_branch_stays_head_without_a_note() {
    let world = world();
    let author = world.author();
    let (id, created) = create(&author, &["src/a.rs:1-2"]);
    assert_eq!(stderr(&created), format!("recorded {}\n", line(&id)));
    assert_eq!(pinned_commit(&author, &id), head(&author));
    assert_eq!(ok(&author, &["check"]), CLEAN);
}

#[test]
fn an_unpublished_head_pins_the_merge_base_when_the_cited_files_are_identical() {
    let world = world();
    let author = world.author();
    let base = head(&author);
    git(&author, &["checkout", "-q", "-b", "feature"]);
    write(&author, "src/b.rs", &format!("{}more\n", numbered(10)));
    commit_all(&author, "feature work");
    let (id, created) = create(&author, &["src/a.rs:1-2"]);
    assert_eq!(stderr(&created), format!("recorded {}\n", line(&id)));
    assert_eq!(pinned_commit(&author, &id), base);
    assert_eq!(ok(&author, &["check"]), CLEAN);
}

#[test]
fn an_unpublished_head_with_changed_cited_files_is_pinned_with_a_note() {
    let world = world();
    let author = world.author();
    git(&author, &["checkout", "-q", "-b", "feature"]);
    write(&author, "src/a.rs", &format!("{}more\n", numbered(10)));
    commit_all(&author, "feature work");
    let tip = head(&author);
    let (id, created) = create(&author, &["src/a.rs:1-2"]);
    assert_eq!(
        stderr(&created),
        format!(
            "note: pinned to {}, which is not on any remote branch; run backlog repin after it is merged\nrecorded {}\n",
            short(&tip),
            line(&id)
        )
    );
    assert_eq!(pinned_commit(&author, &id), tip);
    assert_eq!(ok(&author, &["check"]), CLEAN);
}

const NOT_YET: &str = "nothing to repin yet: HEAD is not on a remote branch; push or merge first\n";

fn entry_text(dir: &Path, id: &str) -> String {
    std::fs::read_to_string(dir.join(format!("backlog/{id}.toml"))).expect("read")
}

#[test]
fn repin_on_an_unpushed_branch_changes_nothing_until_head_is_on_a_remote_branch() {
    let world = world();
    let author = world.author();
    git(&author, &["checkout", "-q", "-b", "work2"]);
    write(&author, "src/a.rs", &format!("{}more\n", numbered(10)));
    commit_all(&author, "feature work");
    let (id, _) = create(&author, &["src/a.rs:1-2"]);
    let pinned = pinned_commit(&author, &id);
    commit_all(&author, "feature entry");
    let before = entry_text(&author, &id);
    assert_eq!(ok(&author, &["check"]), CLEAN);

    for args in [
        vec!["repin"],
        vec!["repin", "--dry"],
        vec!["repin", id.as_str()],
    ] {
        let out = run(&author, &args);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(stdout(&out), NOT_YET);
        assert_eq!(stderr(&out), "");
        assert_eq!(entry_text(&author, &id), before);
        assert_eq!(git(&author, &["status", "--porcelain"]), "");
    }
    assert_eq!(pinned_commit(&author, &id), pinned);

    git(&author, &["checkout", "-q", "main"]);
    git(&author, &["merge", "-q", "--squash", "work2"]);
    let squash = commit_all(&author, "squash");
    git(&author, &["push", "-q", "origin", "main"]);
    assert_eq!(
        ok(&author, &["check"]),
        format!(
            "warning: pins: 1 entry is pinned to a commit that is on no remote branch; run backlog repin: {id}\n0 errors, 1 warnings\n"
        )
    );
    assert_eq!(
        ok(&author, &["repin"]),
        format!("repinned {id} {} -> {}\n", short(&pinned), short(&squash))
    );
    assert_eq!(ok(&author, &["check"]), CLEAN);
}

#[test]
fn editing_locations_uses_the_same_pin_chooser() {
    let world = world();
    let author = world.author();
    let (id, _) = create(&author, &["src/a.rs:1-2"]);
    git(&author, &["checkout", "-q", "-b", "feature"]);
    write(&author, "src/a.rs", &format!("{}more\n", numbered(10)));
    let tip = commit_all(&author, "feature work");
    let out = run(&author, &["edit", &id, "src/a.rs:3"]);
    assert_eq!(stdout(&out), format!("edited {}\n", line(&id)));
    assert_eq!(
        stderr(&out),
        format!(
            "note: pinned to {}, which is not on any remote branch; run backlog repin after it is merged\n",
            short(&tip)
        )
    );
    assert_eq!(pinned_commit(&author, &id), tip);
}

#[test]
fn a_fresh_clone_gets_one_aggregated_warning_and_repair_refs_fixes_it() {
    let world = world();
    let author = world.author();
    let (first, _) = create(&author, &["src/a.rs:1-2"]);
    let (second, _) = create(&author, &["src/b.rs:3"]);
    let pinned = head(&author);
    commit_all(&author, "entries");
    git(&author, &["push", "-q", "origin", "main"]);
    let clone = world.clone_as("clone");
    let mut ids = [first.clone(), second.clone()];
    ids.sort();
    assert_eq!(
        ok(&clone, &["check"]),
        format!(
            "warning: pin refs: 2 entries have no local pin ref (normal in a fresh clone or CI); backlog repair-refs recreates them: {}, {}\n0 errors, 1 warnings\n",
            ids[0], ids[1]
        )
    );
    let findings: serde_json::Value =
        serde_json::from_str(&stdout(&run(&clone, &["check", "-r"]))).expect("json");
    assert_eq!(findings.as_array().expect("array").len(), 1);
    let repaired = ok(&clone, &["repair-refs"]);
    assert_eq!(
        repaired,
        format!(
            "created refs/backlog/{}/{pinned}\ncreated refs/backlog/{}/{pinned}\ncreated 2, repointed 0, already fine 0, unrepairable 0\n",
            ids[0], ids[1]
        )
    );
    assert_eq!(ok(&clone, &["check"]), CLEAN);
}

#[test]
fn a_squash_merged_pin_is_reported_and_repinned_in_the_authors_clone() {
    let squashed = squashed();
    let author = squashed.world.author();
    let id = &squashed.id;
    assert_eq!(
        ok(&author, &["check"]),
        format!(
            "warning: pins: 1 entry is pinned to a commit that is on no remote branch; run backlog repin: {id}\n0 errors, 1 warnings\n"
        )
    );
    assert_eq!(
        ok(&author, &["repin", "--dry"]),
        format!(
            "would repin {id} {} -> {}\n",
            short(&squashed.pinned),
            short(&squashed.squash)
        )
    );
    assert_eq!(pinned_commit(&author, id), squashed.pinned);
    assert_eq!(
        ok(&author, &["repin"]),
        format!(
            "repinned {id} {} -> {}\n",
            short(&squashed.pinned),
            short(&squashed.squash)
        )
    );
    assert_eq!(pinned_commit(&author, id), squashed.squash);
    assert_eq!(ok(&author, &["check"]), CLEAN);
    assert_eq!(ok(&author, &["repin"]), "nothing to repin\n");
}

#[test]
fn a_squash_merged_pin_is_guided_in_a_fresh_clone() {
    let squashed = squashed();
    let id = &squashed.id;
    let clone = squashed.world.clone_as("clone");
    let missing = short(&squashed.pinned);
    assert_eq!(
        ok(&clone, &["check"]),
        format!(
            "warning: pins: 1 entry pins a commit that is not in this clone; fix each with backlog edit <id> <locations> after checking the lines at HEAD; backlog repin prints the command: {id}\n0 errors, 1 warnings\n"
        )
    );

    let shown = ok(&clone, &["show", id]);
    let notices: Vec<&str> = shown
        .lines()
        .filter(|line| line.starts_with("ref: ") || line.starts_with("NOTICE: "))
        .collect();
    assert_eq!(
        notices,
        vec![
            format!(
                "ref: HEAD ({}), not the pinned commit",
                short(&squashed.squash)
            ),
            format!(
                "NOTICE: neither the pinned ref nor added_at_commit exists in this clone; the lines below are at HEAD and may differ from the cited ones; re-pin with backlog repin {id} or backlog edit {id} <locations>"
            ),
        ]
    );

    let located = run(&clone, &["locate", id]);
    assert_eq!(located.status.code(), Some(1));
    assert_eq!(
        stderr(&located),
        format!(
            "error: entry {id}: its pinned commit {missing} is not in this clone\n  help: re-pin with backlog repin {id} or backlog edit {id} <locations>\n"
        )
    );

    let repaired = run(&clone, &["repair-refs"]);
    assert_eq!(repaired.status.code(), Some(0));
    assert_eq!(
        stdout(&repaired),
        format!(
            "unrepairable: {id} names commit {}, which is not in this clone\ncreated 0, repointed 0, already fine 0, unrepairable 1\n1 unrepairable: the commits are not in this clone; fix each with backlog edit <id> <locations> (backlog repin prints the command)\n",
            squashed.pinned
        )
    );

    let repin = run(&clone, &["repin"]);
    assert_eq!(repin.status.code(), Some(1));
    assert_eq!(
        stdout(&repin),
        format!(
            "{id}: needs a manual edit: pinned commit {missing} is not in this clone, so the cited lines cannot be checked; once you have checked them at HEAD, run: backlog edit {id} src/a.rs:1-2\n"
        )
    );

    let edited = run(&clone, &["edit", id, "src/a.rs:1-2"]);
    assert_eq!(stdout(&edited), format!("edited {}\n", line(id)));
    assert_eq!(stderr(&edited), "");
    assert_eq!(pinned_commit(&clone, id), squashed.squash);
    assert_eq!(ok(&clone, &["check"]), CLEAN);
}

#[test]
fn repin_defers_before_asking_for_a_manual_edit_when_head_is_not_on_a_remote_branch() {
    let world = world();
    let author = world.author();
    git(&author, &["checkout", "-q", "-b", "work2"]);
    write(&author, "src/a.rs", &format!("{}more\n", numbered(10)));
    commit_all(&author, "feature work");
    let (id, _) = create(&author, &["src/a.rs:1-2"]);
    write(&author, "src/a.rs", &format!("changed\n{}", numbered(10)));
    commit_all(&author, "move the cited lines");
    let before = entry_text(&author, &id);
    let out = run(&author, &["repin", &id]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), NOT_YET);
    assert_eq!(entry_text(&author, &id), before);
}

#[test]
fn a_fresh_clone_only_offers_repair_refs_for_pins_it_can_recreate() {
    let squashed = squashed();
    let author = squashed.world.author();
    let (second, _) = create(&author, &["src/b.rs:3"]);
    commit_all(&author, "second entry");
    git(&author, &["push", "-q", "origin", "main"]);
    let clone = squashed.world.clone_as("clone");
    let id = &squashed.id;
    assert_eq!(
        ok(&clone, &["check"]),
        format!(
            "warning: pin refs: 1 entry has no local pin ref (normal in a fresh clone or CI); backlog repair-refs recreates them: {second}\nwarning: pins: 1 entry pins a commit that is not in this clone; fix each with backlog edit <id> <locations> after checking the lines at HEAD; backlog repin prints the command: {id}\n0 errors, 2 warnings\n"
        )
    );
    let repaired = ok(&clone, &["repair-refs"]);
    let lines: Vec<&str> = repaired.lines().collect();
    assert_eq!(
        lines.get(lines.len().saturating_sub(2)..),
        Some(
            [
                "created 1, repointed 0, already fine 0, unrepairable 1",
                "1 unrepairable: the commits are not in this clone; fix each with backlog edit <id> <locations> (backlog repin prints the command)"
            ]
            .as_slice()
        )
    );
}

#[test]
fn repin_follows_lines_that_moved() {
    let squashed = squashed();
    let author = squashed.world.author();
    let id = &squashed.id;
    write(
        &author,
        "src/a.rs",
        &format!(
            "top
{}tail
",
            numbered(10)
        ),
    );
    let tip = commit_all(&author, "move lines");
    git(&author, &["push", "-q", "origin", "main"]);
    let out = run(&author, &["repin", id]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out),
        format!(
            "repinned {id} {} -> {} (src/a.rs:1-2 -> src/a.rs:2-3)
",
            short(&squashed.pinned),
            short(&tip)
        )
    );
    assert_eq!(pinned_commit(&author, id), tip);
    assert_eq!(ok(&author, &["check"]), CLEAN);
}

#[test]
fn repin_asks_for_a_manual_edit_when_the_cited_lines_changed() {
    let squashed = squashed();
    let author = squashed.world.author();
    let id = &squashed.id;
    write(
        &author,
        "src/a.rs",
        &format!(
            "rewritten
{}",
            &numbered(10)[7..]
        ),
    );
    commit_all(&author, "rewrite");
    git(&author, &["push", "-q", "origin", "main"]);
    let out = run(&author, &["repin", id]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stdout(&out),
        format!(
            "{id}: needs a manual edit: src/a.rs:1-2  modified -> src/a.rs:2-2 (edited; the entry may be stale) [approximate: the pinned commit is not an ancestor of HEAD]; update the locations, then run: backlog edit {id} src/a.rs:1-2
"
        )
    );
    assert_eq!(pinned_commit(&author, id), squashed.pinned);
}

#[test]
fn repin_skips_resolved_entries() {
    let world = world();
    let author = world.author();
    git(&author, &["checkout", "-q", "-b", "feature"]);
    write(&author, "src/a.rs", &format!("{}more\n", numbered(10)));
    commit_all(&author, "feature work");
    let (id, _) = create(&author, &["src/a.rs:1-2"]);
    ok(&author, &["resolve", &id]);
    assert_eq!(ok(&author, &["repin"]), "nothing to repin\n");
    assert_eq!(
        ok(&author, &["repin", &id]),
        format!("{id}: skipped, it is resolved\n")
    );
}

#[test]
fn a_pin_ref_that_points_elsewhere_is_an_error_and_repair_refs_fixes_it() {
    let dir = solo();
    let (id, _) = create(dir.path(), &["src/a.rs:1-2"]);
    let pinned = head(dir.path());
    write(dir.path(), "src/b.rs", "x\n");
    let later = commit_all(dir.path(), "later");
    let name = format!("refs/backlog/{id}/{pinned}");
    git(dir.path(), &["update-ref", &name, &later]);
    let check = run(dir.path(), &["check"]);
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(
        stdout(&check),
        format!(
            "error: {name}: pin ref {name} points to {later}, not to the commit it names; backlog repair-refs fixes it\n1 errors, 0 warnings\n"
        )
    );
    assert_eq!(
        ok(dir.path(), &["repair-refs"]),
        format!("repointed {name}\ncreated 0, repointed 1, already fine 0, unrepairable 0\n")
    );
    assert_eq!(git(dir.path(), &["rev-parse", &name]), pinned);
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
}

#[test]
fn show_says_one_commit_behind_and_not_an_ancestor() {
    let dir = solo();
    let (id, _) = create(dir.path(), &["src/a.rs:1-2"]);
    let pinned = head(dir.path());
    write(dir.path(), "src/b.rs", "x\n");
    commit_all(dir.path(), "next");
    let ref_line = |dir: &Path| {
        ok(dir, &["show", &id])
            .lines()
            .find(|line| line.starts_with("ref: "))
            .expect("ref line")
            .to_owned()
    };
    assert_eq!(
        ref_line(dir.path()),
        format!(
            "ref: refs/backlog/{id}/{pinned} ({}), 1 commit behind HEAD",
            short(&pinned)
        )
    );
    write(dir.path(), "src/b.rs", "y\n");
    commit_all(dir.path(), "again");
    assert_eq!(
        ref_line(dir.path()),
        format!(
            "ref: refs/backlog/{id}/{pinned} ({}), 2 commits behind HEAD",
            short(&pinned)
        )
    );

    git(dir.path(), &["checkout", "-q", "-b", "other", "HEAD~2"]);
    write(dir.path(), "src/b.rs", "z\n");
    commit_all(dir.path(), "diverge");
    let (side, _) = create(dir.path(), &["src/a.rs:3"]);
    let side_pin = head(dir.path());
    git(dir.path(), &["checkout", "-q", "main"]);
    assert_eq!(
        ok(dir.path(), &["show", &side])
            .lines()
            .find(|line| line.starts_with("ref: "))
            .expect("ref line"),
        format!(
            "ref: refs/backlog/{side}/{side_pin} ({}), not an ancestor of HEAD",
            short(&side_pin)
        )
    );
}

fn gc(dir: &Path, dry: bool) -> String {
    ok(
        dir,
        if dry {
            &["gc-refs", "--dry"]
        } else {
            &["gc-refs"]
        },
    )
}

const KEPT: &str =
    "kept 1 pin ref(s) whose entry exists only in another branch, worktree or stash\n";

#[test]
fn gc_refs_keeps_the_pin_of_an_entry_created_in_another_worktree() {
    let dir = solo();
    let tmp = TempDir::new().expect("tempdir");
    let other = tmp.path().join("other");
    git(
        dir.path(),
        &[
            "worktree",
            "add",
            "-q",
            other.to_str().expect("utf8"),
            "-b",
            "side",
        ],
    );
    let (id, _) = create(&other, &["src/a.rs:1-2"]);
    let name = format!("refs/backlog/{id}/{}", head(&other));
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted 0 pin ref(s)\n{KEPT}")
    );
    assert_eq!(pin_ref_names(dir.path()), vec![name.clone()]);
    std::fs::remove_file(other.join(format!("backlog/{id}.toml"))).expect("remove");
    assert_eq!(
        gc(dir.path(), true),
        format!("would delete {name}\nwould delete 1 pin ref(s)\n")
    );
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted {name}\ndeleted 1 pin ref(s)\n")
    );
    assert_eq!(pin_ref_names(dir.path()), Vec::<String>::new());
}

#[test]
fn gc_refs_keeps_the_pin_of_an_entry_staged_in_another_worktree() {
    let dir = solo();
    let tmp = TempDir::new().expect("tempdir");
    let other = tmp.path().join("other");
    git(
        dir.path(),
        &[
            "worktree",
            "add",
            "-q",
            other.to_str().expect("utf8"),
            "-b",
            "side",
        ],
    );
    let (id, _) = create(&other, &["src/a.rs:1-2"]);
    git(&other, &["add", &format!("backlog/{id}.toml")]);
    std::fs::remove_file(other.join(format!("backlog/{id}.toml"))).expect("remove");
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted 0 pin ref(s)\n{KEPT}")
    );
}

#[test]
fn gc_refs_keeps_the_pin_of_an_entry_that_only_a_stash_holds() {
    let dir = solo();
    let (id, _) = create(dir.path(), &["src/a.rs:1-2"]);
    let name = format!("refs/backlog/{id}/{}", head(dir.path()));
    git(
        dir.path(),
        &["stash", "push", "-u", "-q", "-m", "pins-test"],
    );
    assert!(!dir.path().join(format!("backlog/{id}.toml")).exists());
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted 0 pin ref(s)\n{KEPT}")
    );
    git(dir.path(), &["stash", "drop", "-q"]);
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted {name}\ndeleted 1 pin ref(s)\n")
    );
}

#[test]
fn gc_refs_keeps_the_pin_of_an_entry_that_only_a_staged_stash_holds() {
    let dir = solo();
    let (id, _) = create(dir.path(), &["src/a.rs:1-2"]);
    git(dir.path(), &["add", &format!("backlog/{id}.toml")]);
    git(dir.path(), &["stash", "push", "-q", "-m", "pins-test"]);
    assert!(!dir.path().join(format!("backlog/{id}.toml")).exists());
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted 0 pin ref(s)\n{KEPT}")
    );
}

#[test]
fn gc_refs_keeps_the_pin_of_an_entry_that_only_another_branch_holds() {
    let dir = solo();
    git(dir.path(), &["checkout", "-q", "-b", "side"]);
    let (id, _) = create(dir.path(), &["src/a.rs:1-2"]);
    let name = format!("refs/backlog/{id}/{}", head(dir.path()));
    commit_all(dir.path(), "entry");
    git(dir.path(), &["checkout", "-q", "main"]);
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted 0 pin ref(s)\n{KEPT}")
    );
    git(dir.path(), &["branch", "-q", "-D", "side"]);
    assert_eq!(
        gc(dir.path(), false),
        format!("deleted {name}\ndeleted 1 pin ref(s)\n")
    );
}

#[test]
fn gc_refs_keeps_the_pin_of_an_entry_that_only_a_remote_branch_holds() {
    let world = world();
    let author = world.author();
    git(&author, &["checkout", "-q", "-b", "feature"]);
    create(&author, &["src/a.rs:1-2"]);
    commit_all(&author, "entry");
    git(&author, &["push", "-q", "origin", "feature"]);
    git(&author, &["checkout", "-q", "main"]);
    git(&author, &["branch", "-q", "-D", "feature"]);
    assert_eq!(gc(&author, false), format!("deleted 0 pin ref(s)\n{KEPT}"));
}

#[test]
fn gc_refs_says_nothing_extra_when_every_entry_is_in_the_checkout() {
    let dir = solo();
    create(dir.path(), &["src/a.rs:1-2"]);
    assert_eq!(gc(dir.path(), false), "deleted 0 pin ref(s)\n");
}
