use std::fs::{self, File};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use backlog::check::{Finding, Level};
use backlog::fingerprint::backlog_fingerprint;
use backlog::hook::{
    BoxError, DENY_REASON, Decision, HookEnv, POST_GUIDANCE, hook_backlog_dir, hook_post, hook_pre,
    post_output, pre_is_inert, pre_output, run_post, run_pre,
};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::{Value, json};
use tempfile::TempDir;

const SERENA: &str = "mcp__plugin_serena_serena__";
const ORIGINAL: &str = "original";
const TAMPERED: &str = "tampered";
const FILESYSTEM_SETTLE: Duration = Duration::from_millis(20);
const TEMP_STATE_DIR_NAME: &str = "backlog-hooks";
const SEVEN_DAYS_SECS: u64 = 7 * 24 * 60 * 60;
const ADOPT_REASON: &str =
    "backlog edit <id> --adopt re-seals a hand-edited entry; only the user approves this";
const MIGRATE_REASON: &str =
    "backlog migrate re-seals every entry it upgrades; only the user approves this";

fn deny_with(verb: &str) -> Decision {
    Decision::Deny {
        reason: format!("{DENY_REASON}. Blocked: `{verb}` on an entry file."),
    }
}

fn deny_plain() -> Decision {
    Decision::Deny {
        reason: DENY_REASON.to_owned(),
    }
}

fn decide(env: &HookEnv, tool: &str, input: Value) -> Decision {
    let payload = json!({"tool_name": tool, "tool_input": input, "cwd": env.pwd.as_str()});
    hook_pre(&payload, env).unwrap()
}

fn is_denied(decision: &Decision) -> bool {
    matches!(decision, Decision::Deny { .. })
}

struct Probe {
    fixture: Fixture,
    env: HookEnv,
}

impl Probe {
    fn new() -> Self {
        let fixture = Fixture::new();
        let env = fixture.env();
        Self { fixture, env }
    }

    fn decide(&self, tool: &str, input: Value) -> Decision {
        decide(&self.env, tool, input)
    }

    fn denied(&self, tool: &str, input: Value) -> bool {
        is_denied(&self.decide(tool, input))
    }

    fn serena_denied(&self, tool: &str, input: Value) -> bool {
        self.denied(&format!("{SERENA}{tool}"), input)
    }

    fn bash_denied(&self, command: &str) -> bool {
        self.denied("Bash", json!({"command": command}))
    }
}

#[test]
fn serena_shell_commands_are_classified_like_bash() {
    let probe = Probe::new();
    let shell = |input: Value| probe.serena_denied("execute_shell_command", input);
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
    let probe = Probe::new();
    assert_eq!(
        probe.decide("Bash", json!({"command": "rm backlog/abc123.toml"})),
        deny_with("rm")
    );
    assert_eq!(
        probe.decide("Bash", json!({"command": "ls backlog"})),
        Decision::Allow
    );
    assert!(probe.bash_denied("git mv backlog/abc123.toml /tmp/x"));
}

#[test]
fn the_powershell_tool_is_classified_by_the_powershell_tokenizer() {
    let probe = Probe::new();
    let at = |command: &str| probe.decide("PowerShell", json!({"command": command}));
    assert_eq!(
        at("Set-Content backlog/abc123.toml 'x'"),
        deny_with("Set-Content writes backlog/abc123.toml")
    );
    assert_eq!(
        at(r"Remove-Item -Path backlog\abc123.toml"),
        deny_with(r"Remove-Item deletes backlog\abc123.toml")
    );
    assert_eq!(
        at("'x' | Out-File -FilePath backlog/abc123.toml"),
        deny_with("Out-File writes backlog/abc123.toml")
    );
    assert_eq!(
        at("Get-ChildItem backlog | Remove-Item"),
        deny_with("Remove-Item changes the entries piped into it")
    );
    assert_eq!(
        at("Move-Item backlog/abc123.toml x.txt"),
        deny_with("Move-Item moves backlog/abc123.toml")
    );
    assert_eq!(
        at("Copy-Item x.txt backlog/abc123.toml"),
        deny_with("Copy-Item copies onto backlog/abc123.toml")
    );
    assert_eq!(at("Copy-Item backlog/abc123.toml x.txt"), Decision::Allow);
    assert_eq!(
        at("if (Test-Path backlog/abc123.toml) { 'yes' }"),
        Decision::Allow
    );
    assert_eq!(
        at("Get-Content backlog/abc123.toml | Set-Content $env:TEMP/copy.toml"),
        Decision::Allow
    );
    assert_eq!(
        at("node -e \"require('fs').writeFileSync('backlog/abc123.toml','x')\""),
        deny_with("node script")
    );
    assert_eq!(at("Get-Content backlog/abc123.toml"), Decision::Allow);
    assert_eq!(at("Get-ChildItem backlog"), Decision::Allow);
    assert_eq!(at("git status"), Decision::Allow);
    assert_eq!(at("backlog list"), Decision::Allow);
    assert_eq!(at("Set-Content notes.txt x"), Decision::Allow);
}

#[test]
fn bash_runs_powershell_and_node_one_liners_through_the_classifier() {
    let probe = Probe::new();
    for command in [
        "powershell -c \"Set-Content backlog/abc123.toml x\"",
        "pwsh -NoProfile -Command \"Remove-Item backlog/abc123.toml\"",
        "node -e \"require('fs').writeFileSync('backlog/abc123.toml','x')\"",
        "powershell -EncodedCommand AAAA",
    ] {
        assert!(probe.bash_denied(command), "{command}");
    }
    for command in [
        "powershell -c \"Get-Content backlog/abc123.toml\"",
        "node -e \"console.log(1)\"",
        "git commit --no-verify -m wip",
    ] {
        assert!(!probe.bash_denied(command), "{command}");
    }
}

#[test]
fn re_sealing_commands_ask_instead_of_deny() {
    let probe = Probe::new();
    let ask = |reason: &str| Decision::Ask {
        reason: reason.to_owned(),
    };
    for tool in ["Bash", "PowerShell"] {
        let at = |command: &str| probe.decide(tool, json!({"command": command}));
        assert_eq!(at("backlog edit abc123 --adopt"), ask(ADOPT_REASON));
        assert_eq!(at("just backlog edit abc123 --adopt"), ask(ADOPT_REASON));
        assert_eq!(at("backlog migrate"), ask(MIGRATE_REASON));
        assert_eq!(at("backlog migrate --dry-run"), Decision::Allow);
        assert_eq!(at("backlog migrate --dry-run -r"), Decision::Allow);
        assert_eq!(at("backlog edit abc123 --note x"), Decision::Allow);
        assert_eq!(at("backlog list"), Decision::Allow);
    }
    assert_eq!(
        probe.decide(
            &format!("{SERENA}execute_shell_command"),
            json!({"command": "backlog migrate"})
        ),
        ask(MIGRATE_REASON)
    );
    assert_eq!(
        probe.decide("Bash", json!({"command": "git commit --no-verify -m wip"})),
        Decision::Allow
    );
    assert_eq!(
        probe.decide(
            "Bash",
            json!({"command": "backlog migrate; rm backlog/abc123.toml"})
        ),
        deny_with("rm")
    );
}

#[test]
fn the_ask_decision_prints_the_ask_protocol() {
    let probe = Probe::new();
    let payload = json!({"session_id": "s", "tool_name": "Bash", "cwd": probe.env.pwd.as_str(),
        "tool_input": {"command": "backlog edit abc123 --adopt"}})
    .to_string();
    let output: Value =
        serde_json::from_str(&run_pre(&payload, &probe.env).unwrap().unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "ask",
            "permissionDecisionReason": ADOPT_REASON,
        }})
    );
}

#[test]
fn serena_replace_in_files_is_denied_whenever_its_scope_could_include_entries() {
    let probe = Probe::new();
    let replace = |scope: Value| {
        let mut input = json!({"needle": "a", "repl": "b", "mode": "literal"});
        input
            .as_object_mut()
            .unwrap()
            .extend(scope.as_object().unwrap().clone());
        probe.serena_denied("replace_in_files", input)
    };
    let absolute = format!("{}/backlog", probe.fixture.repo);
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
        json!({"relative_path": absolute}),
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
    let probe = Probe::new();
    for tool in ["delete_lines", "replace_lines", "insert_at_line"] {
        assert!(
            probe.serena_denied(tool, json!({"relative_path": "backlog/abc123.toml"})),
            "{tool}"
        );
        assert!(
            !probe.serena_denied(tool, json!({"relative_path": "src/lib.rs"})),
            "{tool}"
        );
    }
    assert!(probe.denied("Write", json!({"path": "backlog/abc123.toml"})));
    assert!(probe.denied(
        "Write",
        json!({"paths": ["src/a.rs", "backlog/abc123.toml"]})
    ));
    assert!(probe.denied("Write", json!({"paths": "backlog/abc123.toml"})));
    assert!(!probe.denied("Write", json!({"paths": ["src/a.rs", 3, null]})));
}

#[test]
fn edit_tools_are_denied_on_entry_files_only() {
    let probe = Probe::new();
    let repo = &probe.fixture.repo;
    for tool in ["Edit", "Write", "MultiEdit"] {
        let at = |path: String| probe.decide(tool, json!({"file_path": path}));
        assert_eq!(at(format!("{repo}/backlog/abc123.toml")), deny_plain());
        assert_eq!(at("backlog/abc123.toml".into()), deny_plain());
        assert_eq!(at(format!("{repo}/backlog/.config.toml")), Decision::Allow);
        assert_eq!(at(format!("{repo}/src/main.rs")), Decision::Allow);
        assert_eq!(at(format!("{repo}/other/abc123.toml")), Decision::Allow);
        assert_eq!(at(format!("{repo}/backlog/notes.md")), Decision::Allow);
    }
    assert_eq!(
        probe.decide(
            "NotebookEdit",
            json!({"notebook_path": format!("{repo}/backlog/abc123.toml")})
        ),
        deny_plain()
    );
    assert_eq!(
        probe.decide(
            "NotebookEdit",
            json!({"notebook_path": format!("{repo}/n.ipynb")})
        ),
        Decision::Allow
    );
}

#[test]
fn serena_write_tools_are_denied_on_entry_files() {
    let probe = Probe::new();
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
            probe.serena_denied(tool, json!({"relative_path": "backlog/abc123.toml"})),
            "{tool}"
        );
        assert!(
            !probe.serena_denied(tool, json!({"relative_path": "src/lib.rs"})),
            "{tool}"
        );
    }
    assert!(!probe.serena_denied(
        "find_symbol",
        json!({"relative_path": "backlog/abc123.toml"})
    ));
    assert!(!probe.serena_denied("read_file", json!({"relative_path": "backlog/abc123.toml"})));
    assert!(!probe.denied(
        "Read",
        json!({"file_path": format!("{}/backlog/abc123.toml", probe.fixture.repo)})
    ));
    assert!(!probe.denied("Edit", json!({})));
    assert!(!probe.denied("", json!({})));
    assert!(!probe.denied("Edit", Value::Null));
}

#[test]
fn any_mcp_server_with_a_write_tool_is_guarded() {
    let probe = Probe::new();
    let repo = &probe.fixture.repo;
    let entry = format!("{repo}/backlog/abc123.toml");
    for (tool, input) in [
        (
            "mcp__serena__replace_content",
            json!({"relative_path": "backlog/abc123.toml"}),
        ),
        (
            "mcp__Desktop_Commander__write_file",
            json!({"path": entry.as_str(), "content": "x"}),
        ),
        (
            "mcp__Desktop_Commander__edit_block",
            json!({"file_path": entry.as_str()}),
        ),
        (
            "mcp__Desktop_Commander__move_file",
            json!({"source": "notes.txt", "destination": entry.as_str()}),
        ),
        (
            "mcp__other__apply_patch",
            json!({"paths": ["backlog/abc123.toml"]}),
        ),
        (
            "mcp__Windows-MCP__MultiEdit",
            json!({"path": entry.as_str()}),
        ),
        (
            "mcp__Windows-MCP__FileSystem",
            json!({"mode": "write", "path": entry.as_str()}),
        ),
        (
            "mcp__other__unrecognised_tool",
            json!({"path": entry.as_str()}),
        ),
    ] {
        assert_eq!(probe.decide(tool, input), deny_plain(), "{tool}");
    }
    for (tool, input) in [
        (
            "mcp__Desktop_Commander__read_file",
            json!({"path": entry.as_str()}),
        ),
        (
            "mcp__serena__find_symbol",
            json!({"relative_path": "backlog/abc123.toml"}),
        ),
        (
            "mcp__Desktop_Commander__write_file",
            json!({"path": format!("{repo}/src/a.rs")}),
        ),
        (
            "mcp__Desktop_Commander__list_directory",
            json!({"path": format!("{repo}/backlog")}),
        ),
        (
            "mcp__Windows-MCP__FileSystem",
            json!({"mode": "read", "path": entry.as_str()}),
        ),
    ] {
        assert_eq!(probe.decide(tool, input), Decision::Allow, "{tool}");
    }
}

#[test]
fn viewer_and_uploader_tools_may_name_an_entry_while_write_looking_tools_may_not() {
    let probe = Probe::new();
    let entry = format!("{}/backlog/abc123.toml", probe.fixture.repo);
    for tool in [
        "mcp__plugin_pdf-viewer_pdf__display_pdf",
        "mcp__playwright__browser_file_upload",
        "mcp__plugin_playwright_playwright__browser_file_upload",
        "mcp__x__view_file",
        "mcp__x__show_file",
        "mcp__x__preview_file",
        "mcp__x__open_file",
        "mcp__x__upload_file",
        "mcp__x__attach_file",
        "mcp__x__inspect_file",
        "mcp__x__take_screenshot",
        "mcp__x__view_settings",
        "mcp__x__reset_view",
    ] {
        for input in [
            json!({"path": entry.as_str()}),
            json!({"paths": [entry.as_str()]}),
            json!({"file_path": entry.as_str()}),
        ] {
            assert_eq!(probe.decide(tool, input), Decision::Allow, "{tool}");
        }
    }
    for tool in [
        "mcp__x__save_file",
        "mcp__x__write_file",
        "mcp__x__edit_file",
        "mcp__x__replace_text",
        "mcp__x__delete_file",
        "mcp__x__remove_file",
        "mcp__x__move_file",
        "mcp__x__create_file",
        "mcp__x__append_file",
        "mcp__x__patch_file",
        "mcp__x__insert_text",
        "mcp__x__update_file",
        "mcp__x__set_file",
        "mcp__x__set_preview",
        "mcp__x__frobnicate",
    ] {
        assert_eq!(
            probe.decide(tool, json!({"path": entry.as_str()})),
            deny_plain(),
            "{tool}"
        );
        assert_eq!(
            probe.decide(tool, json!({"paths": [entry.as_str()]})),
            deny_plain(),
            "{tool}"
        );
    }
}

#[test]
fn a_command_field_on_any_tool_goes_through_the_classifier() {
    let probe = Probe::new();
    let at = |tool: &str, command: &str| probe.decide(tool, json!({"command": command}));
    assert_eq!(
        at(
            "mcp__Desktop_Commander__start_process",
            "rm backlog/abc123.toml"
        ),
        deny_with("rm")
    );
    assert_eq!(
        at(
            "mcp__Desktop_Commander__start_process",
            "Set-Content backlog/abc123.toml x"
        ),
        deny_with("Set-Content writes backlog/abc123.toml")
    );
    assert_eq!(
        at(
            "mcp__Windows-MCP__PowerShell",
            "Remove-Item backlog/abc123.toml"
        ),
        deny_with("Remove-Item deletes backlog/abc123.toml")
    );
    assert_eq!(
        at("mcp__Desktop_Commander__start_process", "git status"),
        Decision::Allow
    );
    assert_eq!(
        at(&format!("{SERENA}Bash"), "rm backlog/abc123.toml"),
        deny_with("rm")
    );
}

#[test]
fn a_plain_tool_name_under_an_mcp_prefix_stays_passive() {
    let probe = Probe::new();
    assert_eq!(
        probe.decide(
            &format!("{SERENA}Read"),
            json!({"file_path": "backlog/abc123.toml"})
        ),
        Decision::Allow
    );
}

#[test]
fn a_call_without_a_path_or_a_command_is_inert() {
    let inert = |tool: &str, input: Value| {
        pre_is_inert(&json!({"tool_name": tool, "tool_input": input, "cwd": "/nonexistent/x"}))
    };
    assert!(inert(
        "Grep",
        json!({"pattern": "backlog", "glob": "*.toml"})
    ));
    assert!(inert("Glob", json!({"pattern": "backlog/*.toml"})));
    assert!(inert(
        "WebFetch",
        json!({"url": "https://example.com/a.toml"})
    ));
    assert!(inert("Read", json!({"file_path": "backlog/abc123.toml"})));
    assert!(inert("TodoWrite", json!({"todos": []})));
    assert!(inert("mcp__serena__find_symbol", json!({"name_path": "x"})));
    assert!(inert(
        "mcp__serena__find_symbol",
        json!({"relative_path": "backlog/abc123.toml"})
    ));
    assert!(inert("Edit", json!({})));
    assert!(inert("Bash", json!({})));
    assert!(inert("Bash", json!({"command": ""})));
    assert!(!inert("Bash", json!({"command": "ls"})));
    assert!(!inert("PowerShell", json!({"command": "ls"})));
    assert!(!inert("Write", json!({"file_path": "a.txt"})));
    assert!(!inert(
        "mcp__serena__replace_content",
        json!({"relative_path": "a"})
    ));
    assert!(!inert("mcp__serena__replace_in_files", json!({})));
    assert!(!inert(
        "mcp__other__start_process",
        json!({"command": "ls"})
    ));
    assert!(!pre_is_inert(&json!([1])));
}

#[test]
fn an_inert_call_is_allowed_without_touching_the_filesystem() {
    let env = HookEnv {
        project_dir: Some(Utf8PathBuf::from("/nonexistent/project")),
        backlog_path: Some("nowhere".to_owned()),
        pwd: Utf8PathBuf::from("/nonexistent/pwd"),
    };
    for (tool, input) in [
        ("Grep", json!({"pattern": "x"})),
        ("Glob", json!({"pattern": "*.toml"})),
        ("WebFetch", json!({"url": "https://example.com"})),
        ("Read", json!({"file_path": "backlog/abc123.toml"})),
    ] {
        assert_eq!(decide(&env, tool, input), Decision::Allow);
    }
    assert_eq!(
        run_pre(r#"{"tool_name":"Grep","tool_input":{}}"#, &env).unwrap(),
        None
    );
}

#[test]
fn the_backlog_is_found_from_a_subdirectory_session() {
    let fixture = Fixture::new();
    let sub = fixture.repo.join("src/deep");
    fs::create_dir_all(&sub).unwrap();
    for project_dir in [Some(sub.clone()), None] {
        let env = HookEnv {
            project_dir,
            backlog_path: None,
            pwd: sub.clone(),
        };
        let at = |path: &str| decide(&env, "Write", json!({"file_path": path}));
        assert_eq!(at("../../backlog/abc123.toml"), deny_plain());
        assert_eq!(
            at(fixture.repo.join("backlog/abc123.toml").as_str()),
            deny_plain()
        );
        assert_eq!(at("a.toml"), Decision::Allow);
        assert_eq!(
            decide(
                &env,
                "Bash",
                json!({"command": "rm ../../backlog/abc123.toml"})
            ),
            deny_with("rm")
        );
        assert_eq!(
            decide(
                &env,
                "PowerShell",
                json!({"command": r"Remove-Item ..\..\backlog\abc123.toml"})
            ),
            deny_with(r"Remove-Item deletes ..\..\backlog\abc123.toml")
        );
    }
}

#[test]
fn a_session_in_the_parent_of_several_repositories_guards_every_backlog() {
    let fixture = Fixture::new();
    let parent = fixture.repo.parent().unwrap().to_path_buf();
    let other = parent.join("other");
    fs::create_dir_all(other.join("backlog")).unwrap();
    fs::write(other.join("backlog/.config.toml"), "schema = 2\n").unwrap();
    fs::create_dir_all(parent.join("plain/notes")).unwrap();
    let env = HookEnv {
        project_dir: Some(parent.clone()),
        backlog_path: None,
        pwd: parent.clone(),
    };
    let write = |path: &str| decide(&env, "Write", json!({"file_path": path}));
    assert_eq!(write("repo/backlog/abc123.toml"), deny_plain());
    assert_eq!(write("other/backlog/abc123.toml"), deny_plain());
    assert_eq!(write("plain/notes/abc123.toml"), Decision::Allow);
    assert_eq!(write("other/backlog/.config.toml"), Decision::Allow);
    assert_eq!(
        decide(
            &env,
            "Bash",
            json!({"command": "rm other/backlog/abc123.toml"})
        ),
        deny_with("rm")
    );
    assert_eq!(
        decide(
            &env,
            "PowerShell",
            json!({"command": r"Set-Content other\backlog\abc123.toml x"})
        ),
        deny_with(r"Set-Content writes other\backlog\abc123.toml")
    );
    assert_eq!(
        decide(
            &env,
            "Bash",
            json!({"command": "rm plain/notes/abc123.toml"})
        ),
        Decision::Allow
    );
}

#[test]
fn an_absolute_path_into_another_repository_is_guarded() {
    let fixture = Fixture::new();
    let parent = fixture.repo.parent().unwrap().to_path_buf();
    let elsewhere = parent.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let env = HookEnv {
        project_dir: Some(elsewhere.clone()),
        backlog_path: None,
        pwd: elsewhere,
    };
    let entry = fixture.entry("abc123");
    assert_eq!(
        decide(&env, "Edit", json!({"file_path": entry.as_str()})),
        deny_plain()
    );
    assert_eq!(
        decide(&env, "Bash", json!({"command": format!("rm {entry}")})),
        deny_with("rm")
    );
}

#[test]
fn a_custom_backlog_directory_is_guarded() {
    let fixture = Fixture::new();
    let custom = fixture.repo.join("docs/tasks");
    fs::create_dir_all(&custom).unwrap();
    fs::write(custom.join(".config.toml"), "schema = 2\n").unwrap();
    fs::write(fixture.repo.join(".backlog.toml"), "dir = \"docs/tasks\"\n").unwrap();
    fs::remove_file(fixture.dir().join(".config.toml")).unwrap();
    let env = fixture.env();
    let write = |path: &str| decide(&env, "Write", json!({"file_path": path}));
    assert_eq!(write("docs/tasks/abc123.toml"), deny_plain());
    assert_eq!(write("docs/tasks/.config.toml"), Decision::Allow);
    assert_eq!(write("backlog/abc123.toml"), Decision::Allow);
    assert_eq!(
        decide(
            &env,
            "Bash",
            json!({"command": "rm docs/tasks/abc123.toml"})
        ),
        deny_with("rm")
    );
}

#[test]
fn the_configured_backlog_path_is_guarded_even_without_a_config_file() {
    let fixture = Fixture::new();
    let absolute = fixture.repo.parent().unwrap().join("abs-backlog");
    for (configured, written) in [
        (
            "rel-backlog".to_owned(),
            "rel-backlog/abc123.toml".to_owned(),
        ),
        (
            absolute.as_str().to_owned(),
            format!("{absolute}/abc123.toml"),
        ),
    ] {
        let env = HookEnv {
            backlog_path: Some(configured),
            ..fixture.env()
        };
        assert_eq!(
            decide(&env, "Edit", json!({"file_path": written})),
            deny_plain()
        );
        assert_eq!(
            decide(&env, "Edit", json!({"file_path": "src/abc123.toml"})),
            Decision::Allow
        );
    }
}

#[test]
fn the_project_dir_guards_a_backlog_the_working_directory_does_not_reach() {
    let fixture = Fixture::new();
    let outside = fixture.repo.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let env = HookEnv {
        project_dir: Some(fixture.repo.clone()),
        backlog_path: None,
        pwd: outside.clone(),
    };
    assert_eq!(
        decide(
            &env,
            "Write",
            json!({"file_path": "../repo/backlog/abc123.toml"})
        ),
        deny_plain()
    );
    assert_eq!(
        decide(&env, "Write", json!({"file_path": "abc123.toml"})),
        Decision::Allow
    );
}

#[test]
fn the_hook_backlog_directory_follows_the_payload_cwd_then_the_project_dir() {
    let fixture = Fixture::new();
    let sub = fixture.repo.join("src");
    fs::create_dir_all(&sub).unwrap();
    let outside = fixture.repo.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let env = HookEnv {
        project_dir: None,
        backlog_path: None,
        pwd: outside.clone(),
    };
    let found = |payload: Value, env: &HookEnv| hook_backlog_dir(&payload, env);
    assert_eq!(
        found(json!({"cwd": sub.as_str()}), &env),
        Some(fixture.dir())
    );
    assert_eq!(found(json!({"cwd": outside.as_str()}), &env), None);
    assert_eq!(found(json!({}), &env), None);
    let with_project = HookEnv {
        project_dir: Some(fixture.repo.clone()),
        ..env.clone()
    };
    assert_eq!(
        found(json!({"cwd": outside.as_str()}), &with_project),
        Some(fixture.dir())
    );
    assert_eq!(found(json!({}), &with_project), Some(fixture.dir()));
    let missing = HookEnv {
        backlog_path: Some("nowhere".to_owned()),
        ..env
    };
    assert_eq!(found(json!({"cwd": sub.as_str()}), &missing), None);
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
    fs::write(real.join("proj/backlog/.config.toml"), "schema = 2\n").unwrap();
    fs::write(real.join("proj/backlog/abc123.toml"), "x\n").unwrap();
    symlink(&real, &link).unwrap();
    let direct = real.join("proj");
    let linked = link.join("proj");
    let probe = |cwd: &Utf8Path, tool: &str, input: Value| {
        let env = HookEnv {
            project_dir: None,
            backlog_path: None,
            pwd: cwd.to_path_buf(),
        };
        is_denied(&decide(&env, tool, input))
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

#[test]
fn the_entry_script_prints_the_deny_protocol() {
    let probe = Probe::new();
    let repo = probe.fixture.repo.clone();
    let write = |path: &str| {
        json!({"session_id": "s", "hook_event_name": "PreToolUse", "tool_name": "Write",
            "tool_use_id": "toolu_1", "cwd": repo.as_str(),
            "tool_input": {"file_path": path, "content": "x"}})
        .to_string()
    };
    let denied = run_pre(&write(&format!("{repo}/backlog/abc123.toml")), &probe.env)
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
    assert_eq!(denied.lines().count(), 1);
    assert_eq!(
        run_pre(&write(&format!("{repo}/backlog/.config.toml")), &probe.env).unwrap(),
        None
    );
    let bash = json!({"session_id": "s", "tool_name": "Bash", "cwd": repo.as_str(),
        "tool_input": {"command": "rm backlog/abc123.toml"}})
    .to_string();
    let bash_out: Value =
        serde_json::from_str(&run_pre(&bash, &probe.env).unwrap().unwrap()).unwrap();
    assert_eq!(bash_out["hookSpecificOutput"]["permissionDecision"], "deny");
}

#[test]
fn the_entry_script_prints_the_post_protocol() {
    let message = "The backlog check reports:\n- x.toml: bad \"quoted\"";
    let parsed: Value = serde_json::from_str(&post_output(message).unwrap()).unwrap();
    assert_eq!(
        parsed,
        json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": message}})
    );
    assert_eq!(
        pre_output(&Decision::Deny {
            reason: "r".to_owned()
        })
        .unwrap(),
        Some(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"r"}}"#
                .to_owned()
        )
    );
    assert_eq!(
        pre_output(&Decision::Ask {
            reason: "r".to_owned()
        })
        .unwrap(),
        Some(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"r"}}"#
                .to_owned()
        )
    );
    assert_eq!(pre_output(&Decision::Allow).unwrap(), None);
}

#[test]
fn bad_input_is_an_error_not_a_decision() {
    let env = Fixture::new().env();
    assert!(run_pre("not json", &env).is_err());
    assert!(run_pre("", &env).is_err());
    assert!(run_post("not json", &env, |_| Ok(Vec::new())).is_err());
    assert!(run_pre("[1]", &env).is_err());
    let error = run_pre("not json", &env).unwrap_err();
    assert_eq!(error.to_string(), "hook payload is not valid JSON");
}

fn counter() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn git(dir: &Utf8Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

struct Fixture {
    _root: TempDir,
    repo: Utf8PathBuf,
    state: Utf8PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::without_git();
        git(&fixture.repo, &["init", "-q"]);
        fixture
    }

    fn without_git() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = backlog::dir::canonicalize(Utf8Path::from_path(root.path()).unwrap()).unwrap();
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

    fn hook_state(&self) -> Utf8PathBuf {
        self.repo.join(".git/backlog/hook-state")
    }

    fn state_file(&self, session: &str) -> Utf8PathBuf {
        self.hook_state().join(format!("{session}.json"))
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

fn report(lines: &[String]) -> String {
    format!(
        "The backlog check reports:\n{}\n{POST_GUIDANCE}",
        lines.join("\n")
    )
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
    assert_eq!(
        fixture.post(&session()),
        Some(report(&[format!("- {id}.toml: seal: does not match")]))
    );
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
    assert_eq!(
        fixture.post(&sid),
        Some(report(&[format!("- {id}.toml: seal: does not match")]))
    );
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
    assert!(!fixture.hook_state().exists());
}

#[test]
fn a_crashed_check_is_retried_on_the_next_call() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    let crashed = fixture.post_with("crash", |_| Err("boom".into()));
    assert!(crashed.is_err());
    assert!(!fixture.state.join("crash.json").exists());
    assert!(!fixture.hook_state().exists());
    let retried = fixture
        .post_with("crash", |_| Ok(vec![finding("x.toml", "bad")]))
        .unwrap()
        .unwrap();
    assert_eq!(retried, report(&["- x.toml: bad".to_owned()]));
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
    assert_eq!(
        advice,
        report(&["- a.toml: one".to_owned(), "- b.toml: two".to_owned()])
    );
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
    assert_eq!(advice, report(&["- x.toml: bad".to_owned()]));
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
    let mut lines = vec![
        format!("- {one}.toml: seal: does not match"),
        format!("- {two}.toml: seal: does not match"),
    ];
    lines.sort();
    assert_eq!(fixture.post(&sid), Some(report(&lines)));
}

#[test]
fn a_new_session_prunes_state_files_older_than_seven_days() {
    let fixture = Fixture::new();
    fixture.create(ORIGINAL);
    let dir = fixture.hook_state();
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
    let dir = fixture.hook_state();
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
    fs::create_dir_all(fixture.hook_state()).unwrap();
    fs::write(fixture.state_file(&sid), "not json").unwrap();
    assert!(fixture.post(&sid).is_some());
}

#[test]
fn the_default_state_directory_is_under_the_git_common_directory() {
    let fixture = Fixture::new();
    let sid = format!("common-{}-{}", std::process::id(), counter());
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    assert!(fixture.state_file(&sid).exists());
    assert!(
        !std::env::temp_dir()
            .join(TEMP_STATE_DIR_NAME)
            .join(format!("{sid}.json"))
            .exists()
    );
}

#[test]
fn a_linked_worktree_shares_the_state_directory_of_its_main_repository() {
    let fixture = Fixture::new();
    git(
        &fixture.repo,
        &["commit", "-q", "--allow-empty", "-m", "init"],
    );
    let linked = fixture.repo.parent().unwrap().join("linked");
    git(&fixture.repo, &["worktree", "add", "-q", linked.as_str()]);
    fs::create_dir_all(linked.join("backlog")).unwrap();
    fs::write(linked.join("backlog/.config.toml"), "schema = 2\n").unwrap();
    let sid = session();
    let env = HookEnv {
        pwd: linked.clone(),
        ..fixture.env()
    };
    let payload = json!({"session_id": sid, "cwd": linked.as_str()});
    assert_eq!(hook_post(&payload, &env, None, scan).unwrap(), None);
    assert!(fixture.state_file(&sid).exists());
    assert!(!linked.join(".git/backlog").exists());
}

#[test]
fn without_git_the_state_falls_back_to_the_system_temp_directory() {
    let fixture = Fixture::without_git();
    let sid = format!("fallback-{}-{}", std::process::id(), counter());
    fixture.create(ORIGINAL);
    assert_eq!(fixture.post(&sid), None);
    let file = Utf8PathBuf::try_from(std::env::temp_dir())
        .unwrap()
        .join(TEMP_STATE_DIR_NAME)
        .join(format!("{sid}.json"));
    assert!(file.exists());
    fs::remove_file(&file).unwrap();
    assert!(!fixture.repo.join(".git").exists());
}

#[test]
fn the_post_hook_finds_the_backlog_from_a_subdirectory_of_the_repository() {
    let fixture = Fixture::new();
    let sub = fixture.repo.join("src/deep");
    fs::create_dir_all(&sub).unwrap();
    let sid = session();
    let id = fixture.create(ORIGINAL);
    let env = HookEnv {
        pwd: sub.clone(),
        ..fixture.env()
    };
    let payload = json!({"session_id": sid, "cwd": sub.as_str()});
    assert_eq!(hook_post(&payload, &env, None, scan).unwrap(), None);
    fixture.tamper(&id);
    let advice = hook_post(&payload, &env, None, scan).unwrap().unwrap();
    assert_eq!(
        advice.lines().nth(1),
        Some(format!("- {id}.toml: seal: does not match").as_str())
    );
    assert_eq!(hook_post(&payload, &env, None, scan).unwrap(), None);
}

#[test]
fn the_post_hook_falls_back_to_the_project_dir_when_the_cwd_has_no_backlog() {
    let fixture = Fixture::new();
    let outside = fixture.repo.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let id = fixture.create(ORIGINAL);
    fixture.tamper(&id);
    let payload = json!({"session_id": session(), "cwd": outside.as_str()});
    let without = HookEnv {
        pwd: outside.clone(),
        ..fixture.env()
    };
    assert_eq!(hook_post(&payload, &without, None, scan).unwrap(), None);
    assert!(!fixture.hook_state().exists());
    let with_project = HookEnv {
        project_dir: Some(fixture.repo.clone()),
        ..without
    };
    let advice = hook_post(&payload, &with_project, None, scan)
        .unwrap()
        .unwrap();
    assert_eq!(
        advice.lines().nth(1),
        Some(format!("- {id}.toml: seal: does not match").as_str())
    );
}

#[test]
fn the_post_hook_honours_a_configured_backlog_path() {
    let fixture = Fixture::new();
    let elsewhere = fixture.repo.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("e1.toml"), TAMPERED).unwrap();
    let env = HookEnv {
        backlog_path: Some(elsewhere.as_str().to_owned()),
        ..fixture.env()
    };
    let sid = format!("configured-{}-{}", std::process::id(), counter());
    let payload = json!({"session_id": sid, "cwd": fixture.repo.as_str()});
    let advice = hook_post(&payload, &env, None, scan).unwrap().unwrap();
    assert_eq!(
        advice.lines().nth(1),
        Some("- e1.toml: seal: does not match")
    );
    fs::remove_file(
        Utf8PathBuf::try_from(std::env::temp_dir())
            .unwrap()
            .join(TEMP_STATE_DIR_NAME)
            .join(format!("{sid}.json")),
    )
    .unwrap();
}

#[test]
fn run_post_wraps_the_message_in_the_post_protocol() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    fixture.tamper(&id);
    let payload = fixture.payload(&session()).to_string();
    let line = run_post(&payload, &fixture.env(), scan).unwrap().unwrap();
    let parsed: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        parsed,
        json!({"hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": report(&[format!("- {id}.toml: seal: does not match")]),
        }})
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
    assert_eq!(
        hook_post(&fixture.payload(&sid), &fixture.env(), None, check).unwrap(),
        Some(report(&[format!("- {id}.toml: seal: does not match")]))
    );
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
    assert_eq!(
        fixture.post(&sid),
        Some(report(&[format!("- {id}.toml: symlink")]))
    );
}

#[test]
fn an_entry_that_vanishes_is_a_change_not_an_error() {
    let fixture = Fixture::new();
    let id = fixture.create(ORIGINAL);
    let before = backlog_fingerprint(&fixture.dir()).unwrap();
    fs::remove_file(fixture.entry(&id)).unwrap();
    assert_ne!(backlog_fingerprint(&fixture.dir()).unwrap(), before);
}

const BIN: &str = env!("CARGO_BIN_EXE_backlog");
const TOO_OLD_NOTICE: &str = "backlog: this repository requires backlog 99.0.0 or later (found CURRENT); the backlog hook is skipped. Run `backlog self update`.\n";

fn run_hook_binary(fixture: &Fixture, hook: &str, payload: &Value) -> std::process::Output {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(BIN)
        .current_dir(&fixture.repo)
        .args(["hook", hook])
        .env_remove("BACKLOG_PATH")
        .env_remove("CLAUDE_PROJECT_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_binary_stays_silent_on_inert_calls_and_warns_on_inspected_ones() {
    let fixture = Fixture::new();
    fs::write(
        fixture.dir().join(".config.toml"),
        "schema = 2\nmin_version = \"99.0.0\"\n",
    )
    .unwrap();
    let call = |tool: &str, input: Value| {
        let payload = json!({"session_id": "s", "tool_name": tool, "tool_input": input,
            "cwd": fixture.repo.as_str()});
        let output = run_hook_binary(&fixture, "pre", &payload);
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let silent = (Some(0), String::new(), String::new());
    assert_eq!(call("Grep", json!({"pattern": "x"})), silent);
    assert_eq!(call("Read", json!({"file_path": "a.rs"})), silent);
    assert_eq!(
        call("Bash", json!({"command": "ls"})),
        (
            Some(0),
            String::new(),
            TOO_OLD_NOTICE.replace("CURRENT", backlog::version::CURRENT)
        )
    );
}

#[test]
fn the_binary_denies_through_the_real_entry_point_from_a_subdirectory() {
    let fixture = Fixture::new();
    let sub = fixture.repo.join("src");
    fs::create_dir_all(&sub).unwrap();
    let payload = json!({"session_id": "s", "tool_name": "PowerShell",
        "tool_input": {"command": "Set-Content ../backlog/abc123.toml x"}, "cwd": sub.as_str()});
    let output = run_hook_binary(&fixture, "pre", &payload);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": format!("{DENY_REASON}. Blocked: `Set-Content writes ../backlog/abc123.toml` on an entry file."),
        }})
    );
}
