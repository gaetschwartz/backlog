use std::path::Path;
use std::process::{Command, Output};

use backlog::entry::EntryId;
use backlog::store::{parse_entry, render_entry};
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

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn repo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    std::fs::write(dir.path().join("src/a.rs"), "one\ntwo\nthree\n").expect("write");
    std::fs::create_dir_all(dir.path().join("backlog")).expect("mkdir");
    std::fs::write(
        dir.path().join("backlog/.config.toml"),
        "schema = 2\ntags_required = 1\ntags = [\"ingest\", \"ui\"]\n",
    )
    .expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn create(dir: &Path, note: &str, extra: &[&str]) -> String {
    let mut args = vec!["create", "--tags", "ingest", "--priority", "2"];
    args.extend_from_slice(extra);
    args.extend_from_slice(&[note, "src/a.rs:1-2"]);
    ok(dir, &args).trim().to_owned()
}

fn line(id: &str, note: &str) -> String {
    format!("`{id}` (P2) {note}")
}

fn force_blocked_by(dir: &Path, id: &str, blockers: &[&str]) {
    let path = dir.join(format!("backlog/{id}.toml"));
    let mut entry = parse_entry(&std::fs::read_to_string(&path).expect("read")).expect("parse");
    entry.blocked_by = blockers.iter().map(|b| EntryId::new(*b)).collect();
    let text = render_entry(&entry.sealed()).expect("render");
    std::fs::write(&path, text).expect("write");
}

fn entry_bytes(dir: &Path, id: &str) -> Vec<u8> {
    std::fs::read(dir.join(format!("backlog/{id}.toml"))).expect("read")
}

fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&ok(dir, args)).expect("json")
}

fn ids(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut full = args.to_vec();
    full.push("-r");
    let mut found: Vec<String> = json(dir, &full)
        .as_array()
        .expect("array")
        .iter()
        .map(|e| e["id"].as_str().expect("id").to_owned())
        .collect();
    found.sort();
    found
}

fn sorted(mut list: Vec<&String>) -> Vec<String> {
    list.sort();
    list.into_iter().cloned().collect()
}

fn pin_refs(dir: &Path) -> String {
    git(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/backlog/",
        ],
    )
}

#[test]
fn resolve_and_reopen_round_trip() {
    let dir = repo();
    let id = create(dir.path(), "first", &[]);
    let refs = pin_refs(dir.path());
    std::fs::write(dir.path().join("src/b.rs"), "x\n").expect("write");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "second"]);
    let head = git(dir.path(), &["rev-parse", "HEAD"]);

    assert_eq!(
        ok(dir.path(), &["resolve", &id, "--note", "fixed it"]),
        format!("resolved {}\n", line(&id, "first"))
    );
    let shown = json(dir.path(), &["show", &id, "-r"]);
    assert_eq!(shown["status"], "resolved");
    assert_eq!(shown["resolved_at_commit"], head.as_str());
    assert_eq!(shown["resolution"], "fixed it");
    assert!(shown["resolved"].is_string());
    assert_eq!(shown["blocks"], serde_json::json!([]));
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
    assert_eq!(pin_refs(dir.path()), refs);

    assert_eq!(
        ok(dir.path(), &["reopen", &id]),
        format!("reopened {}\n", line(&id, "first"))
    );
    let listed = json(dir.path(), &["list", "-r"]);
    assert_eq!(listed[0]["status"], "open");
    for key in ["resolved", "resolved_at_commit", "resolution"] {
        assert!(listed[0].get(key).is_none(), "{key}");
    }
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
    assert_eq!(pin_refs(dir.path()), refs);
}

#[test]
fn resolving_without_a_note_stores_none() {
    let dir = repo();
    let id = create(dir.path(), "first", &[]);
    ok(dir.path(), &["resolve", &id]);
    let listed = json(dir.path(), &["list", "--resolved", "-r"]);
    assert_eq!(listed[0]["status"], "resolved");
    assert!(listed[0].get("resolution").is_none());
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
}

#[test]
fn resolving_twice_is_a_notice_and_changes_nothing() {
    let dir = repo();
    let id = create(dir.path(), "first", &[]);
    ok(dir.path(), &["resolve", &id, "--note", "one"]);
    let file = dir.path().join(format!("backlog/{id}.toml"));
    let before = std::fs::read(&file).expect("read");
    let out = run(dir.path(), &["resolve", &id, "--note", "two"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{id} is already resolved\n")
    );
    assert_eq!(std::fs::read(&file).expect("read"), before);
    assert_eq!(
        ok(dir.path(), &["reopen", &id, &id]),
        format!("reopened {}\n{id} is already open\n", line(&id, "first"))
    );
}

#[test]
fn resolve_reports_an_unknown_id() {
    let dir = repo();
    let out = run(dir.path(), &["resolve", "zzzzzz"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out).lines().next(),
        Some("error: unknown id zzzzzz")
    );
    let out = run(dir.path(), &["reopen", "zzzzzz"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn several_ids_report_each_failure_and_still_apply_the_rest() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &[]);
    let out = run(dir.path(), &["resolve", &a, "zzzzzz", &b]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("resolved {}\nresolved {}\n", line(&a, "a"), line(&b, "b"))
    );
    assert_eq!(
        stderr(&out).lines().next(),
        Some("error: unknown id zzzzzz")
    );
    assert_eq!(
        ids(dir.path(), &["list", "--resolved"]),
        sorted(vec![&a, &b])
    );
}

#[test]
fn list_and_search_default_to_open_entries() {
    let dir = repo();
    let open = create(dir.path(), "needle open", &[]);
    let done = create(dir.path(), "needle done", &[]);
    ok(dir.path(), &["resolve", &done]);

    assert_eq!(ids(dir.path(), &["list"]), vec![open.clone()]);
    assert_eq!(ids(dir.path(), &["list", "--resolved"]), vec![done.clone()]);
    assert_eq!(
        ids(dir.path(), &["list", "--all"]),
        sorted(vec![&open, &done])
    );
    assert_eq!(ids(dir.path(), &["search", "needle"]), vec![open.clone()]);
    assert_eq!(
        ids(dir.path(), &["search", "needle", "--resolved"]),
        vec![done.clone()]
    );
    assert_eq!(
        ids(dir.path(), &["search", "needle", "--all"]),
        sorted(vec![&open, &done])
    );

    let text = ok(dir.path(), &["list", "--all"]);
    let marked: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with(done.as_str()))
        .collect();
    assert_eq!(marked.len(), 1);
    assert!(marked[0].rsplit_once("  [resolved ").is_some());
    let plain: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with(open.as_str()))
        .collect();
    assert!(plain[0].rsplit_once("[resolved").is_none());
}

#[test]
fn conflicting_status_flags_are_a_usage_error() {
    let dir = repo();
    for args in [
        vec!["list", "--resolved", "--all"],
        vec!["list", "--ready", "--blocked"],
        vec!["list", "--ready", "--resolved"],
        vec!["list", "--blocked", "--all"],
        vec!["search", "x", "--ready", "--all"],
    ] {
        let out = run(dir.path(), &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            stderr(&out).starts_with("error: the argument '--"),
            "{args:?}"
        );
    }
}

#[test]
fn ready_and_blocked_follow_open_resolved_and_missing_blockers() {
    let dir = repo();
    let free = create(dir.path(), "free", &[]);
    let open_blocker = create(dir.path(), "open blocker", &[]);
    let done_blocker = create(dir.path(), "done blocker", &[]);
    let gone = create(dir.path(), "gone", &[]);
    let on_open = create(dir.path(), "on open", &["--blocked-by", &open_blocker]);
    let on_done = create(dir.path(), "on done", &["--blocked-by", &done_blocker]);
    let on_gone = create(dir.path(), "on gone", &["--blocked-by", &gone]);
    let mixed = create(
        dir.path(),
        "mixed",
        &["--blocked-by", &format!("{done_blocker},{open_blocker}")],
    );
    let resolved_dependent = create(
        dir.path(),
        "resolved dependent",
        &["--blocked-by", &open_blocker],
    );
    ok(dir.path(), &["resolve", &done_blocker, &resolved_dependent]);
    ok(dir.path(), &["rm", &gone]);

    assert_eq!(
        ids(dir.path(), &["list", "--ready"]),
        sorted(vec![&free, &open_blocker, &on_done])
    );
    assert_eq!(
        ids(dir.path(), &["list", "--blocked"]),
        sorted(vec![&on_open, &on_gone, &mixed])
    );
    assert_eq!(
        ids(dir.path(), &["list", "--blocked", "--priority", "1"]),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            dir.path(),
            &["search", "on", "--blocked", "--tag", "ingest"]
        ),
        sorted(vec![&on_open, &on_gone])
    );
}

#[test]
fn check_reports_each_dependency_cycle_once() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &[]);
    let c = create(dir.path(), "c", &[]);
    let d = create(dir.path(), "d", &[]);
    let e = create(dir.path(), "e", &[]);
    force_blocked_by(dir.path(), &a, &[&b]);
    force_blocked_by(dir.path(), &b, &[&a]);
    force_blocked_by(dir.path(), &c, &[&d]);
    force_blocked_by(dir.path(), &d, &[&e]);
    force_blocked_by(dir.path(), &e, &[&c]);
    let out = run(dir.path(), &["check"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let cycles: Vec<&str> = text
        .lines()
        .filter(|l| l.rsplit_once("dependency cycle").is_some())
        .collect();
    let rotate = |ring: [&String; 3]| {
        let start = (0..3).min_by_key(|i| ring[*i]).expect("non-empty");
        format!(
            "{} -> {} -> {} -> {}",
            ring[start],
            ring[(start + 1) % 3],
            ring[(start + 2) % 3],
            ring[start]
        )
    };
    let two = if a < b {
        format!("{a} -> {b} -> {a}")
    } else {
        format!("{b} -> {a} -> {b}")
    };
    let three = rotate([&c, &d, &e]);
    let mut expected = vec![
        format!(
            "error: {}: blocked_by: dependency cycle {two}",
            a.min(b.clone())
        ),
        format!(
            "error: {}: blocked_by: dependency cycle {three}",
            c.clone().min(d.clone()).min(e.clone())
        ),
    ];
    expected.sort();
    let mut found: Vec<String> = cycles.iter().map(|l| (*l).to_owned()).collect();
    found.sort();
    assert_eq!(found, expected);
    assert_eq!(text.lines().last(), Some("2 errors, 0 warnings"));
}

#[test]
fn a_chain_without_a_loop_is_not_a_cycle() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    create(dir.path(), "c", &["--blocked-by", &format!("{a},{b}")]);
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
}

#[test]
fn show_lists_what_an_entry_blocks() {
    let dir = repo();
    let blocker = create(dir.path(), "blocker", &[]);
    let x = create(dir.path(), "x", &["--blocked-by", &blocker]);
    let y = create(dir.path(), "y", &["--blocked-by", &blocker]);
    let shown = ok(dir.path(), &["show", &blocker]);
    let mut dependents = vec![x.clone(), y.clone()];
    dependents.sort();
    let want = format!("blocks: {}", dependents.join(", "));
    assert_eq!(shown.lines().filter(|l| *l == want).count(), 1);
    let blocked = ok(dir.path(), &["show", &x]);
    assert_eq!(
        blocked.lines().filter(|l| l.starts_with("blocks:")).count(),
        0
    );
    assert_eq!(
        blocked
            .lines()
            .filter(|l| *l == format!("blocked by: {blocker}"))
            .count(),
        1
    );
    let json = json(dir.path(), &["show", &blocker, "-r"]);
    assert_eq!(json["blocks"], serde_json::json!(dependents));
}

#[test]
fn show_prints_the_resolution() {
    let dir = repo();
    let id = create(dir.path(), "first", &[]);
    ok(dir.path(), &["resolve", &id, "--note", "fixed in abc"]);
    let shown = ok(dir.path(), &["show", &id]);
    let at: Vec<&str> = shown
        .lines()
        .filter(|l| l.starts_with("resolved: "))
        .collect();
    assert_eq!(at.len(), 1);
    assert_eq!(
        at[0].rsplit_once(" (").map(|(_, tail)| tail),
        Some("not committed yet)")
    );
    assert_eq!(
        shown
            .lines()
            .filter(|l| *l == "resolution: fixed in abc")
            .count(),
        1
    );
}

#[test]
fn rm_warns_about_dependents_and_still_removes() {
    let dir = repo();
    let blocker = create(dir.path(), "blocker", &[]);
    let dependent = create(dir.path(), "dependent", &["--blocked-by", &blocker]);
    let out = run(dir.path(), &["rm", &blocker]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("removed {}\n", line(&blocker, "blocker"))
    );
    let warning = stderr(&out);
    assert!(warning.starts_with(&format!(
        "warning: {dependent} still lists {blocker} in blocked_by;"
    )));
    assert_eq!(ids(dir.path(), &["list", "--all"]), vec![dependent.clone()]);
    let check = run(dir.path(), &["check"]);
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&check.stdout)
            .lines()
            .filter(|l| *l == format!("error: {dependent}.toml: blocked_by: unknown id {blocker}"))
            .count(),
        1
    );
}

#[test]
fn rm_of_several_blockers_does_not_warn_about_each_other() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    let out = run(dir.path(), &["rm", &a, &b]);
    assert!(out.status.success());
    assert_eq!(stderr(&out), "");
}

fn ring(ids: &[&String]) -> String {
    let start = (0..ids.len()).min_by_key(|i| ids[*i]).expect("non-empty");
    let mut path: Vec<&str> = (0..ids.len())
        .map(|i| ids[(start + i) % ids.len()].as_str())
        .collect();
    path.push(ids[start]);
    path.join(" -> ")
}

#[test]
fn edit_refuses_a_two_cycle() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    let before = entry_bytes(dir.path(), &a);
    let out = run(dir.path(), &["edit", &a, "--blocked-by", &b]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(
        err.contains(&format!("blocked_by: dependency cycle {}", ring(&[&a, &b]))),
        "{err}"
    );
    assert!(
        err.contains(&format!("drop {b} from the blocked_by of {a}")),
        "{err}"
    );
    assert_eq!(entry_bytes(dir.path(), &a), before);
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
}

#[test]
fn edit_refuses_a_three_cycle() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    let c = create(dir.path(), "c", &["--blocked-by", &b]);
    let before = entry_bytes(dir.path(), &a);
    let out = run(dir.path(), &["edit", &a, "--blocked-by", &c]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(
        err.contains(&format!(
            "blocked_by: dependency cycle {}",
            ring(&[&a, &c, &b])
        )),
        "{err}"
    );
    assert!(
        err.contains(&format!("drop {c} from the blocked_by of {a}")),
        "{err}"
    );
    assert_eq!(entry_bytes(dir.path(), &a), before);
}

#[test]
fn edit_still_refuses_self_blocking() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let out = run(dir.path(), &["edit", &a, "--blocked-by", &a]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("an entry cannot block itself"));
    assert!(!stderr(&out).contains("dependency cycle"));
}

#[test]
fn edit_accepts_a_chain_and_a_diamond() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    let c = create(dir.path(), "c", &["--blocked-by", &b]);
    let d = create(dir.path(), "d", &[]);
    ok(
        dir.path(),
        &["edit", &d, "--blocked-by", &format!("{a},{c}")],
    );
    ok(dir.path(), &["edit", &d, "--blocked-by", &b]);
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
}

#[test]
fn an_unrelated_cycle_does_not_block_other_edits() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &[]);
    force_blocked_by(dir.path(), &a, &[&b]);
    force_blocked_by(dir.path(), &b, &[&a]);
    let c = create(dir.path(), "c", &[]);
    let d = create(dir.path(), "d", &[]);
    ok(dir.path(), &["edit", &c, "--blocked-by", &d]);
    ok(dir.path(), &["edit", &c, "--note", "still fine"]);
    ok(
        dir.path(),
        &["edit", &a, "--note", "on the cycle, blockers untouched"],
    );
    let out = run(dir.path(), &["edit", &c, "--blocked-by", &a]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[test]
fn edit_through_resolved_and_dangling_blockers() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    ok(dir.path(), &["resolve", &b, "--note", "done"]);
    let before = entry_bytes(dir.path(), &a);
    let out = run(dir.path(), &["edit", &a, "--blocked-by", &b]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains(&format!("dependency cycle {}", ring(&[&a, &b]))));
    assert_eq!(entry_bytes(dir.path(), &a), before);

    let out = run(dir.path(), &["edit", &a, "--blocked-by", "zzzzzz"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!stderr(&out).contains("dependency cycle"));
}

#[test]
fn adopt_refuses_a_hand_written_cycle() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    let path = dir.path().join(format!("backlog/{a}.toml"));
    let text = std::fs::read_to_string(&path).expect("read");
    let text = text.replace("blocked_by = []", &format!("blocked_by = [\"{b}\"]"));
    assert!(text.contains(&b), "fixture has a blocked_by line");
    std::fs::write(&path, &text).expect("write");
    let out = run(dir.path(), &["edit", &a, "--adopt"]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(
        err.contains(&format!("dependency cycle {}", ring(&[&a, &b]))),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
}

#[test]
fn create_with_existing_blockers_works() {
    let dir = repo();
    let a = create(dir.path(), "a", &[]);
    let b = create(dir.path(), "b", &["--blocked-by", &a]);
    let c = create(dir.path(), "c", &["--blocked-by", &format!("{a},{b}")]);
    assert_eq!(
        json(dir.path(), &["show", &c, "-r"])["blocked_by"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    assert_eq!(ok(dir.path(), &["check"]), CLEAN);
}
