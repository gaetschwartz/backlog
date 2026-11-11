use std::fs::{self, File};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use backlog::check::{Finding, Level};
use backlog::fingerprint::backlog_fingerprint;
#[cfg(unix)]
use backlog::hook::hook_backlog_dir;
use backlog::hook::{
    BoxError, DENY_REASON, Decision, HookEnv, hook_post, hook_pre, post_output, pre_output,
    run_post, run_pre,
};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::{Value, json};
use tempfile::TempDir;

const PROJECT: &str = if cfg!(windows) {
    "C:/tmp/backlog-hook-tests/proj"
} else {
    "/tmp/backlog-hook-tests/proj"
};
const SERENA: &str = "mcp__plugin_serena_serena__";
const ORIGINAL: &str = "original";
const TAMPERED: &str = "tampered";
const FILESYSTEM_SETTLE: Duration = Duration::from_millis(20);
const STATE_DIR_NAME: &str = "backlog-hooks";
const SEVEN_DAYS_SECS: u64 = 7 * 24 * 60 * 60;

fn env() -> HookEnv {
    HookEnv {
        project_dir: None,
        backlog_path: None,
        pwd: Utf8PathBuf::from(PROJECT),
        tmpdir: None,
    }
}

fn decide(env: &HookEnv, tool: &str, input: Value) -> Decision {
    let payload = json!({"tool_name": tool, "tool_input": input, "cwd": PROJECT});
    hook_pre(&payload, env).unwrap()
}

fn denied(tool: &str, input: Value) -> bool {
    matches!(decide(&env(), tool, input), Decision::Deny { .. })
}

fn serena_denied(tool: &str, input: Value) -> bool {
    denied(&format!("{SERENA}{tool}"), input)
}

fn bash_denied(command: &str) -> bool {
    denied("Bash", json!({"command": command}))
}

#[test]
fn serena_shell_commands_are_classified_like_bash() {
    let shell = |input: Value| serena_denied("execute_shell_command", input);
    assert!(shell(json!({"command": "rm backlog/abc123.toml"})));
    assert!(shell(json!({"command": "echo x > backlog/abc123.toml"})));
    assert!(!shell(json!({"command": "just backlog list"})));
    assert!(!shell(json!({"command": "backlog list"})));
    assert!(!shell(json!({"command": "cat backlog/abc123.toml"})));
    assert!(shell(
        json!({"command": "rm abc123.toml", "cwd": "backlog"})
    ));
    assert!(!shell(json!({"command": "rm abc123.toml", "cwd": "src"})));
}

#[test]
fn bash_is_denied_with_the_blocked_verb_in_the_reason() {
    let decision = decide(&env(), "Bash", json!({"command": "rm backlog/abc123.toml"}));
    assert_eq!(
        decision,
        Decision::Deny {
            reason: format!("{DENY_REASON}. Blocked: `rm` on an entry file.")
        }
    );
    assert_eq!(
        decide(&env(), "Bash", json!({"command": "ls backlog"})),
        Decision::Allow
    );
    assert!(bash_denied("git mv backlog/abc123.toml /tmp/x"));
}

#[test]
fn serena_replace_in_files_is_denied_whenever_its_scope_could_include_entries() {
    let replace = |scope: Value| {
        let mut input = json!({"needle": "a", "repl": "b", "mode": "literal"});
        input
            .as_object_mut()
            .unwrap()
            .extend(scope.as_object().unwrap().clone());
        serena_denied("replace_in_files", input)
    };
    for case in [
        json!({"relative_path": "", "paths_include_glob": "backlog/*.toml"}),
        json!({"relative_path": "backlog"}),
        json!({"relative_path": "backlog/"}),
        json!({"relative_path": ""}),
        json!({"relative_path": "."}),
        json!({"relative_path": "", "paths_include_glob": "*.toml"}),
        json!({"relative_path": "", "paths_include_glob": "**"}),
        json!({"relative_path": "", "paths_include_glob": "**/*.toml"}),
        json!({"relative_path": "backlog/abc123.toml"}),
        json!({"relative_path": format!("{PROJECT}/backlog")}),
        json!({}),
    ] {
        assert!(replace(case.clone()), "{case}");
    }
    for case in [
        json!({"relative_path": "src"}),
        json!({"relative_path": "src", "paths_include_glob": "**/*.rs"}),
        json!({"relative_path": "", "paths_include_glob": "**/*.rs"}),
        json!({"relative_path": "", "paths_include_glob": "src/**"}),
        json!({"relative_path": "backlog/.config.toml"}),
        json!({"relative_path": "docs"}),
    ] {
        assert!(!replace(case.clone()), "{case}");
    }
}

#[test]
fn every_serena_line_edit_tool_is_covered() {
    for tool in ["delete_lines", "replace_lines", "insert_at_line"] {
        assert!(
            serena_denied(tool, json!({"relative_path": "backlog/abc123.toml"})),
            "{tool}"
        );
        assert!(
            !serena_denied(tool, json!({"relative_path": "src/lib.rs"})),
            "{tool}"
        );
    }
    assert!(denied("Write", json!({"path": "backlog/abc123.toml"})));
    assert!(denied(
        "Write",
        json!({"paths": ["src/a.rs", "backlog/abc123.toml"]})
    ));
    assert!(denied("Write", json!({"paths": "backlog/abc123.toml"})));
    assert!(!denied("Write", json!({"paths": ["src/a.rs", 3, null]})));
}

#[test]
fn edit_tools_are_denied_on_entry_files_only() {
    for tool in ["Edit", "Write", "MultiEdit"] {
        let at = |path: String| denied(tool, json!({"file_path": path}));
        assert!(at(format!("{PROJECT}/backlog/abc123.toml")), "{tool}");
        assert!(at("backlog/abc123.toml".into()), "{tool}");
        assert!(!at(format!("{PROJECT}/backlog/.config.toml")), "{tool}");
        assert!(!at(format!("{PROJECT}/src/main.rs")), "{tool}");
        assert!(!at(format!("{PROJECT}/other/abc123.toml")), "{tool}");
        assert!(!at(format!("{PROJECT}/backlog/notes.md")), "{tool}");
    }
    assert!(denied(
        "NotebookEdit",
        json!({"notebook_path": format!("{PROJECT}/backlog/abc123.toml")})
    ));
    assert!(!denied(
        "NotebookEdit",
        json!({"notebook_path": format!("{PROJECT}/n.ipynb")})
    ));
}

#[test]
fn serena_write_tools_are_denied_on_entry_files() {
    for tool in [
        "create_text_file",
        "replace_content",
        "replace_in_files",
        "replace_symbol_body",
        "insert_after_symbol",
        "insert_before_symbol",
        "rename_symbol",
        "safe_delete_symbol",
    ] {
        assert!(
            serena_denied(tool, json!({"relative_path": "backlog/abc123.toml"})),
            "{tool}"
        );
        assert!(
            !serena_denied(tool, json!({"relative_path": "src/lib.rs"})),
            "{tool}"
        );
    }
    assert!(!serena_denied(
        "find_symbol",
        json!({"relative_path": "backlog/abc123.toml"})
    ));
    assert!(!serena_denied(
        "read_file",
        json!({"relative_path": "backlog/abc123.toml"})
    ));
    assert!(!denied(
        "Read",
        json!({"file_path": format!("{PROJECT}/backlog/abc123.toml")})
    ));
    assert!(!denied("Edit", json!({})));
    assert!(!denied("", json!({})));
    assert!(!denied("Edit", Value::Null));
}

#[test]
fn a_serena_prefix_does_not_make_a_plain_tool_name_match() {
    assert!(!denied(
        &format!("{SERENA}Edit"),
        json!({"file_path": "backlog/abc123.toml"})
    ));
    assert!(!denied(
        &format!("{SERENA}Bash"),
        json!({"command": "rm backlog/abc123.toml"})
    ));
}

#[cfg(unix)]
#[test]
fn symlinked_spellings_of_the_backlog_are_resolved() {
    let real_root = tempfile::tempdir().unwrap();
    let link_root = tempfile::tempdir().unwrap();
    let real = Utf8PathBuf::try_from(real_root.path().canonicalize().unwrap()).unwrap();
    let link = Utf8PathBuf::try_from(link_root.path().canonicalize().unwrap())
        .unwrap()
        .join("link");
    fs::create_dir_all(real.join("proj/backlog")).unwrap();
    fs::write(real.join("proj/backlog/abc123.toml"), "x\n").unwrap();
    symlink(&real, &link).unwrap();
    let direct = real.join("proj");
    let linked = link.join("proj");
    let probe = |cwd: &Utf8Path, tool: &str, input: Value| {
        let payload = json!({"tool_name": tool, "tool_input": input, "cwd": cwd.as_str()});
        let env = HookEnv {
            pwd: cwd.to_path_buf(),
            ..env()
        };
        matches!(hook_pre(&payload, &env).unwrap(), Decision::Deny { .. })
    };
    let real_entry = real.join("proj/backlog/abc123.toml");
    let linked_entry = linked.join("backlog/abc123.toml");
    assert!(probe(
        &linked,
        "Write",
        json!({"file_path": real_entry.as_str()})
    ));
    assert!(probe(
        &direct,
        "Write",
        json!({"file_path": linked_entry.as_str()})
    ));
    assert!(probe(
        &linked,
        "Write",
        json!({"file_path": "backlog/abc123.toml"})
    ));
    assert!(probe(
        &linked,
        "Write",
        json!({"file_path": linked.join("backlog/newfile.toml").as_str()})
    ));
    assert!(probe(
        &linked,
        "Bash",
        json!({"command": format!("rm {real_entry}")})
    ));
    assert!(probe(
        &direct,
        "Bash",
        json!({"command": format!("rm {linked_entry}")})
    ));
    assert!(!probe(
        &linked,
        "Bash",
        json!({"command": "cat backlog/abc123.toml"})
    ));
    assert!(!probe(
        &linked,
        "Write",
        json!({"file_path": linked.join("src/a.rs").as_str()})
    ));
}

#[cfg(unix)]
#[test]
fn the_backlog_directory_follows_the_configured_path_and_the_project_dir() {
    let write_to = |env: &HookEnv, file: &str| {
        matches!(
            decide(env, "Edit", json!({"file_path": file})),
            Decision::Deny { .. }
        )
    };
    let configured = HookEnv {
        backlog_path: Some("/tmp/elsewhere".into()),
        ..env()
    };
    assert!(write_to(&configured, "/tmp/elsewhere/abc123.toml"));
    let relative = HookEnv {
        backlog_path: Some("rel".into()),
        ..env()
    };
    assert!(write_to(&relative, &format!("{PROJECT}/rel/abc123.toml")));
    let rooted = HookEnv {
        project_dir: Some("/tmp/root".into()),
        ..env()
    };
    assert!(write_to(&rooted, "/tmp/root/backlog/abc123.toml"));
    assert!(!write_to(
        &rooted,
        &format!("{PROJECT}/backlog/abc123.toml")
    ));
}

#[cfg(unix)]
#[test]
fn the_backlog_directory_base_falls_back_from_project_dir_to_payload_cwd_to_pwd() {
    let tmp = Utf8PathBuf::try_from(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let payload = json!({"cwd": "/tmp/backlog-hook-tests/from-payload"});
    let from_payload = hook_backlog_dir(&payload, &env());
    assert_eq!(
        from_payload,
        tmp.join("backlog-hook-tests/from-payload/backlog")
    );
    let from_pwd = hook_backlog_dir(&json!({}), &env());
    assert_eq!(from_pwd, tmp.join("backlog-hook-tests/proj/backlog"));
    let project = HookEnv {
        project_dir: Some("/tmp/backlog-hook-tests/p".into()),
        ..env()
    };
    assert_eq!(
        hook_backlog_dir(&payload, &project),
        tmp.join("backlog-hook-tests/p/backlog")
    );
}

#[test]
fn the_entry_script_prints_the_deny_protocol() {
    let write = |path: &str| {
        json!({"session_id": "s", "hook_event_name": "PreToolUse", "tool_name": "Write",
            "tool_use_id": "toolu_1", "cwd": PROJECT,
            "tool_input": {"file_path": path, "content": "x"}})
        .to_string()
    };
    let denied = run_pre(&write(&format!("{PROJECT}/backlog/abc123.toml")), &env())
        .unwrap()
        .unwrap();
    let parsed: Value = serde_json::from_str(&denied).unwrap();
    assert_eq!(
        parsed,
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": DENY_REASON,
        }})
    );
    assert!(DENY_REASON.contains("backlog create"));
    assert!(!denied.contains('\n'));
    assert_eq!(
        run_pre(&write(&format!("{PROJECT}/backlog/.config.toml")), &env()).unwrap(),
        None
    );
    let bash = json!({"session_id": "s", "tool_name": "Bash", "cwd": PROJECT,
        "tool_input": {"command": "rm backlog/abc123.toml"}})
    .to_string();
    let bash_out: Value = serde_json::from_str(&run_pre(&bash, &env()).unwrap().unwrap()).unwrap();
    assert_eq!(bash_out["hookSpecificOutput"]["permissionDecision"], "deny");
}

#[test]
fn the_entry_script_prints_the_post_protocol() {
    let message = "The backlog check reports:\n- x.toml: bad \"quoted\"";
    let parsed: Value = serde_json::from_str(&post_output(message)).unwrap();
    assert_eq!(
        parsed,
        json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": message}})
    );
    assert_eq!(
        pre_output("r"),
        r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"r"}}"#
    );
}

#[test]
fn bad_input_is_an_error_not_a_decision() {
    assert!(run_pre("not json", &env()).is_err());
    assert!(run_pre("", &env()).is_err());
    assert!(run_post("not json", &env(), |_| Ok(Vec::new())).is_err());
    assert!(run_pre("[1]", &env()).is_err());
    let error = run_pre("not json", &env()).unwrap_err();
    assert_eq!(error.to_string(), "hook payload is not valid JSON");
}

fn counter() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

struct Fixture {
    _root: TempDir,
    repo: Utf8PathBuf,
    state: Utf8PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = Utf8PathBuf::try_from(root.path().canonicalize().unwrap()).unwrap();
        let repo = base.join("repo");
        fs::create_dir_all(repo.join("backlog")).unwrap();
        fs::write(
            repo.join("backlog/.config.toml"),
            "schema = 2\ntags = [\"ingest\"]\n",
        )
        .unwrap();
        let state = base.join("state");
        fs::create_dir_all(&state).unwrap();
        Self {
            _root: root,
            repo,
            state,
        }
    }

    fn dir(&self) -> Utf8PathBuf {
        self.repo.join("backlog")
    }

    fn entry(&self, id: &str) -> Utf8PathBuf {
        self.dir().join(format!("{id}.toml"))
    }

    fn state_file(&self, session: &str) -> Utf8PathBuf {
        self.state
            .join(STATE_DIR_NAME)
            .join(format!("{session}.json"))
    }

    fn create(&self, text: &str) -> String {
        let id = format!("e{}", counter());
        settle();
        fs::write(self.entry(&id), text).unwrap();
        id
    }

    fn tamper(&self, id: &str) {
        let path = self.entry(id);
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace(ORIGINAL, TAMPERED);
        settle();
        fs::write(path, text).unwrap();
    }

    fn restore(&self, id: &str) {
        let path = self.entry(id);
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace(TAMPERED, ORIGINAL);
        settle();
        fs::write(path, text).unwrap();
    }

    fn env(&self) -> HookEnv {
        HookEnv {
            project_dir: None,
            backlog_path: None,
            pwd: self.repo.clone(),
            tmpdir: Some(self.state.clone()),
        }
    }

    fn payload(&self, session: &str) -> Value {
        json!({"session_id": session, "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_use_id": "toolu_1", "cwd": self.repo.as_str(), "tool_input": {}})
    }

    fn post(&self, session: &str) -> Option<String> {
        hook_post(&self.payload(session), &self.env(), None, scan).unwrap()
    }

    fn post_with<F>(
        &self,
        session: &str,
        check: F,
    ) -> Result<Option<String>, backlog::hook::HookError>
    where
        F: FnOnce(&Utf8Path) -> Result<Vec<Finding>, BoxError>,
    {
        hook_post(
            &self.payload(session),
            &self.env(),
            Some(&self.state),
            check,
        )
    }
}

fn settle() {
    sleep(FILESYSTEM_SETTLE);
}

fn session() -> String {
    format!("session-{}", counter())
}

fn finding(place: &str, message: &str) -> Finding {
    Finding::new(Level::Error, place, message)
}

fn scan(dir: &Utf8Path) -> Result<Vec<Finding>, BoxError> {
    let mut lines = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".toml") || name == ".config.toml" {
            continue;
        }
        if entry.metadata()?.file_type().is_symlink() {
            lines.push(finding(&name, "symlink"));
        } else if fs::read_to_string(entry.path())?.contains(TAMPERED) {
            lines.push(finding(&name, "seal: does not match"));
        }
    }
    Ok(lines)
}

fn stored_violations(fixture: &Fixture, session: &str) -> Value {
    let text = fs::read_to_string(fixture.state_file(session)).unwrap();
    let state: Value = serde_json::from_str(&text).unwrap();
    state["violations"].clone()
}

#[test]
fn the_first_call_is_a_baseline_check() {
    let fixture = Fixture::new();
    let sid = session();
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    assert_eq!(fixture.post(&sid), None);
    assert!(fixture.state_file(&sid).exists());
    let text = fs::read_to_string(fixture.state_file(&sid)).unwrap();
    let state: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(state.as_object().unwrap().len(), 2);
    assert!(state["fingerprint"].is_string());
    assert_eq!(state["violations"], json!([]));
}

#[test]
fn a_broken_baseline_is_reported_on_the_first_call() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    fixture.tamper(&id);
    let advice = fixture.post(&session()).unwrap();
    assert!(advice.contains(&format!("{id}.toml: seal: does not match")));
}

#[test]
fn an_unchanged_backlog_never_runs_the_check() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    assert_eq!(
        fixture.post_with("fixed", |_| Ok(Vec::new())).unwrap(),
        None
    );
    let second = fixture.post_with("fixed", |_| Err("the check ran".into()));
    assert_eq!(second.unwrap(), None);
}

#[test]
fn a_legitimate_change_passes() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    settle();
    fs::write(fixture.entry(&id), "edited properly").unwrap();
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    assert_eq!(fixture.post(&sid), None);
}

#[test]
fn a_hand_edit_is_reported_with_the_guidance_and_only_once() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    fixture.tamper(&id);
    let advice = fixture.post(&sid).unwrap();
    for needle in [
        format!("{id}.toml: seal: does not match"),
        "git restore <file>".to_owned(),
        "backlog create|edit|resolve|reopen|rm".to_owned(),
        "Never recompute a seal".to_owned(),
        "--adopt".to_owned(),
        "backlog repair-refs".to_owned(),
        "backlog gc-refs".to_owned(),
    ] {
        assert!(advice.contains(&needle), "{needle}");
    }
    assert!(advice.starts_with("The backlog check reports:\n- "));
    assert!(!advice.contains("just backlog"));
    assert_eq!(fixture.post(&sid), None);
    assert_eq!(fixture.post(&sid), None);
}

#[test]
fn fixing_the_file_clears_the_state_and_a_new_break_is_reported_again() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    fixture.tamper(&id);
    assert!(fixture.post(&sid).is_some());
    fixture.restore(&id);
    assert_eq!(fixture.post(&sid), None);
    assert_eq!(stored_violations(&fixture, &sid), json!([]));
    fixture.tamper(&id);
    assert!(fixture.post(&sid).is_some());
}

#[test]
fn state_is_kept_per_session() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    let (one, two) = (session(), session());
    assert_eq!(fixture.post(&one), None);
    fixture.tamper(&id);
    assert!(fixture.post(&one).is_some());
    assert_eq!(fixture.post(&one), None);
    assert!(fixture.post(&two).is_some());
    assert_eq!(fixture.post(&two), None);
}

#[test]
fn a_session_id_is_sanitised_into_a_file_name() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post("../a b/é"), None);
    assert!(fixture.state_file("___a_b__").exists());
    let payload = json!({"cwd": fixture.repo.as_str()});
    assert_eq!(
        hook_post(&payload, &fixture.env(), None, scan).unwrap(),
        None
    );
    assert!(fixture.state_file("default").exists());
}

#[test]
fn a_missing_backlog_directory_is_a_no_op() {
    let fixture = Fixture::new();
    fs::remove_dir_all(fixture.dir()).unwrap();
    let sid = session();
    assert_eq!(fixture.post(&sid), None);
    assert_eq!(fixture.post(&sid), None);
    assert!(!fixture.state.join(STATE_DIR_NAME).exists());
}

#[test]
fn a_crashed_check_is_retried_on_the_next_call() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    let crashed = fixture.post_with("crash", |_| Err("boom".into()));
    assert!(crashed.is_err());
    assert!(!fixture.state.join("crash.json").exists());
    assert!(!fixture.state.join(STATE_DIR_NAME).exists());
    let retried = fixture
        .post_with("crash", |_| Ok(vec![finding("x.toml", "bad")]))
        .unwrap()
        .unwrap();
    assert!(retried.contains("x.toml: bad"));
    assert!(fixture.state.join("crash.json").exists());
}

#[test]
fn an_explicit_state_directory_is_used_as_given() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    assert_eq!(
        fixture.post_with("given", |_| Ok(Vec::new())).unwrap(),
        None
    );
    assert!(fixture.state.join("given.json").exists());
}

#[test]
fn lines_are_sorted_and_an_unchanged_violation_set_is_reported_once() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    let lines = || vec![finding("b.toml", "two"), finding("a.toml", "one")];
    let advice = fixture
        .post_with("sorted", |_| Ok(lines()))
        .unwrap()
        .unwrap();
    assert!(advice.starts_with("The backlog check reports:\n- a.toml: one\n- b.toml: two\n"));
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post_with("sorted", |_| Ok(lines())).unwrap(), None);
}

#[test]
fn a_state_file_in_the_old_string_format_is_discarded_and_reported_again() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    fs::create_dir_all(&fixture.state).unwrap();
    fs::write(
        fixture.state.join("old.json"),
        r#"{"fingerprint":"stale","violations":"3f2a"}"#,
    )
    .unwrap();
    let advice = fixture
        .post_with("old", |_| Ok(vec![finding("x.toml", "bad")]))
        .unwrap()
        .unwrap();
    assert!(advice.starts_with(
        "The backlog check reports:
- x.toml: bad
"
    ));
    let stored: Value =
        serde_json::from_str(&fs::read_to_string(fixture.state.join("old.json")).unwrap()).unwrap();
    assert_eq!(
        stored["violations"],
        json!([{"level": "error", "where": "x.toml", "message": "bad"}])
    );
}

#[test]
fn an_unchanged_violation_set_is_reported_once_however_the_directory_changes() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    fixture.tamper(&id);
    assert!(fixture.post(&sid).is_some());
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
}

#[test]
fn a_changed_violation_set_is_reported_again() {
    let fixture = Fixture::new();
    let sid = session();
    let one = fixture.create(ORIGINAL);
    let two = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    fixture.tamper(&one);
    assert!(fixture.post(&sid).is_some());
    fixture.tamper(&two);
    let again = fixture.post(&sid).unwrap();
    assert!(again.contains(&format!("{two}.toml")));
}

#[test]
fn a_new_session_prunes_state_files_older_than_seven_days() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    let dir = fixture.state.join(STATE_DIR_NAME);
    fs::create_dir_all(&dir).unwrap();
    let age = |name: &str, days: u64| {
        let path = dir.join(name);
        fs::write(&path, "{}").unwrap();
        let when = SystemTime::now() - Duration::from_secs(days * SEVEN_DAYS_SECS / 7);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
        path
    };
    let old = age("old.json", 8);
    let recent = age("recent.json", 2);
    assert_eq!(fixture.post(&session()), None);
    assert!(!old.exists());
    assert!(recent.exists());
    let second = session();
    let stale = age("stale.json", 9);
    assert_eq!(fixture.post(&second), None);
    assert_eq!(fixture.post(&second), None);
    assert!(!stale.exists());
}

#[test]
fn an_existing_session_does_not_prune() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    let dir = fixture.state.join(STATE_DIR_NAME);
    let old = dir.join("old.json");
    fs::write(&old, "{}").unwrap();
    let when = SystemTime::now() - Duration::from_secs(8 * SEVEN_DAYS_SECS / 7);
    File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(when)
        .unwrap();
    fixture.tamper(&id);
    assert!(fixture.post(&sid).is_some());
    assert!(old.exists());
}

#[test]
fn an_unreadable_state_file_is_treated_as_a_first_call() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    fixture.tamper(&id);
    fs::create_dir_all(fixture.state.join(STATE_DIR_NAME)).unwrap();
    fs::write(fixture.state_file(&sid), "not json").unwrap();
    assert!(fixture.post(&sid).is_some());
}

#[test]
fn the_default_state_directory_is_under_tmpdir() {
    let fixture = Fixture::new();
    let sid = session();
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    assert!(fixture.state_file(&sid).starts_with(&fixture.state));
    assert!(fixture.state_file(&sid).exists());
}

#[test]
fn run_post_wraps_the_message_in_the_post_protocol() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    fixture.tamper(&id);
    let payload = fixture.payload(&session()).to_string();
    let line = run_post(&payload, &fixture.env(), scan).unwrap().unwrap();
    let parsed: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(parsed["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    assert!(
        parsed["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains(&format!("{id}.toml: seal: does not match"))
    );
}

#[test]
fn the_fingerprint_changes_with_names_sizes_and_mtimes_only() {
    let fixture = Fixture::new();
    let dir = fixture.dir();
    let empty = backlog_fingerprint(&dir).unwrap();
    fixture.create("n");
    let one = backlog_fingerprint(&dir).unwrap();
    assert_ne!(empty, one);
    assert_eq!(backlog_fingerprint(&dir).unwrap(), one);
    settle();
    fs::write(dir.join(".config.toml"), "schema = 2\ntags = [\"x\"]\n").unwrap();
    assert_ne!(backlog_fingerprint(&dir).unwrap(), one);
}

#[test]
fn the_fingerprint_ignores_files_that_are_not_entries_or_config() {
    let fixture = Fixture::new();
    let dir = fixture.dir();
    let before = backlog_fingerprint(&dir).unwrap();
    fs::write(dir.join("notes.md"), "x").unwrap();
    assert_eq!(backlog_fingerprint(&dir).unwrap(), before);
}

fn same_size_edit_keeping_mtime(path: &Utf8Path) {
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    let text = fs::read_to_string(path)
        .unwrap()
        .replace(ORIGINAL, "ORIGINAL");
    settle();
    fs::write(path, text).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

#[test]
fn the_fingerprint_sees_a_same_size_edit_that_keeps_the_mtime() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    let before = backlog_fingerprint(&fixture.dir()).unwrap();
    same_size_edit_keeping_mtime(&fixture.entry(&id));
    assert_ne!(backlog_fingerprint(&fixture.dir()).unwrap(), before);
}

#[test]
fn the_hook_reports_a_same_size_edit_that_keeps_the_mtime() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    same_size_edit_keeping_mtime(&fixture.entry(&id));
    let check = |dir: &Utf8Path| -> Result<Vec<Finding>, BoxError> {
        let text = fs::read_to_string(dir.join(format!("{id}.toml")))?;
        Ok(if text.contains("ORIGINAL") {
            vec![finding(&format!("{id}.toml"), "seal: does not match")]
        } else {
            Vec::new()
        })
    };
    let advice = hook_post(&fixture.payload(&sid), &fixture.env(), None, check)
        .unwrap()
        .unwrap();
    assert!(advice.contains("seal: does not match"));
}

#[cfg(unix)]
#[test]
fn the_fingerprint_includes_symlinks() {
    let fixture = Fixture::new();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    let before = backlog_fingerprint(&fixture.dir()).unwrap();
    let moved = fixture.repo.join("moved.toml");
    fs::rename(fixture.entry(&id), &moved).unwrap();
    symlink(&moved, fixture.entry(&id)).unwrap();
    assert_ne!(backlog_fingerprint(&fixture.dir()).unwrap(), before);
    let advice = fixture.post(&sid).unwrap();
    assert!(advice.contains(&format!("{id}.toml: symlink")));
}

#[test]
fn an_entry_that_vanishes_is_a_change_not_an_error() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    let before = backlog_fingerprint(&fixture.dir()).unwrap();
    fs::remove_file(fixture.entry(&id)).unwrap();
    assert_ne!(backlog_fingerprint(&fixture.dir()).unwrap(), before);
}
