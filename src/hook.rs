use std::fs;
use std::time::{Duration, SystemTime};

use camino::{Utf8Path, Utf8PathBuf};
use oopsie::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tracing::debug;

use crate::check::Finding;
use crate::dir::{self, backlog_dir};
use crate::fingerprint::{Fingerprint, FingerprintError, backlog_fingerprint};
use crate::guard::{classify_bash, is_entry_path, named_enum, real_path, scope_includes_entries};

pub const DENY_REASON: &str = "backlog entries are sealed: change them only with `backlog create`, `backlog edit <id>`, `backlog resolve <id>`, `backlog reopen <id>` or `backlog rm <id>`; never edit an entry file directly and never recompute a seal";
pub const POST_GUIDANCE: &str = "This is advisory: no tool call failed because of it, and `backlog ...` keeps working. `backlog check` prints the full report. For a damaged or missing entry file, restore it with `git restore <file>`, then redo the change through `backlog create|edit|resolve|reopen|rm`. A message that only names a pin ref is repaired with `backlog repair-refs` (missing ref) or `backlog gc-refs` (stale ref). Never recompute a seal, and never run `backlog edit <id> --adopt` unless the user asks.";

const ENV_PROJECT_DIR: &str = "CLAUDE_PROJECT_DIR";
const ENV_TMPDIR: &str = "TMPDIR";
const DEFAULT_TMPDIR: &str = "/tmp";
const STATE_DIR_NAME: &str = "backlog-hooks";
const STATE_FILE_EXTENSION: &str = "json";
const DEFAULT_SESSION: &str = "default";
const STATE_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
const SERENA_PREFIX: &str = "mcp__plugin_serena_serena__";
const ROOT: &str = "/";

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

named_enum! {
    enum PayloadKey {
        ToolName = "tool_name",
        ToolInput = "tool_input",
        Cwd = "cwd",
        SessionId = "session_id",
    }
}

named_enum! {
    enum InputKey {
        FilePath = "file_path",
        NotebookPath = "notebook_path",
        RelativePath = "relative_path",
        Path = "path",
        Paths = "paths",
        PathsIncludeGlob = "paths_include_glob",
        Command = "command",
        Cwd = "cwd",
    }
}

const SCALAR_PATH_KEYS: [InputKey; 4] = [
    InputKey::FilePath,
    InputKey::NotebookPath,
    InputKey::RelativePath,
    InputKey::Path,
];

named_enum! {
    enum PlainTool {
        Edit = "Edit",
        Write = "Write",
        MultiEdit = "MultiEdit",
        NotebookEdit = "NotebookEdit",
        Bash = "Bash",
    }
}

named_enum! {
    enum SerenaTool {
        CreateTextFile = "create_text_file",
        ReplaceContent = "replace_content",
        ReplaceSymbolBody = "replace_symbol_body",
        InsertAfterSymbol = "insert_after_symbol",
        InsertBeforeSymbol = "insert_before_symbol",
        RenameSymbol = "rename_symbol",
        SafeDeleteSymbol = "safe_delete_symbol",
        DeleteLines = "delete_lines",
        ReplaceLines = "replace_lines",
        InsertAtLine = "insert_at_line",
        ReplaceInFiles = "replace_in_files",
        ExecuteShellCommand = "execute_shell_command",
    }
}

#[derive(Clone, Copy)]
enum ToolKind {
    PathWrite,
    ScopedReplace,
    Bash,
    SerenaShell,
    Passive,
}

impl ToolKind {
    fn of(tool_name: &str) -> Self {
        match tool_name.strip_prefix(SERENA_PREFIX) {
            Some(serena) => SerenaTool::parse(serena).map_or(Self::Passive, SerenaTool::kind),
            None => PlainTool::parse(tool_name).map_or(Self::Passive, PlainTool::kind),
        }
    }
}

impl PlainTool {
    fn kind(self) -> ToolKind {
        match self {
            Self::Edit | Self::Write | Self::MultiEdit | Self::NotebookEdit => ToolKind::PathWrite,
            Self::Bash => ToolKind::Bash,
        }
    }
}

impl SerenaTool {
    fn kind(self) -> ToolKind {
        match self {
            Self::CreateTextFile
            | Self::ReplaceContent
            | Self::ReplaceSymbolBody
            | Self::InsertAfterSymbol
            | Self::InsertBeforeSymbol
            | Self::RenameSymbol
            | Self::SafeDeleteSymbol
            | Self::DeleteLines
            | Self::ReplaceLines
            | Self::InsertAtLine => ToolKind::PathWrite,
            Self::ReplaceInFiles => ToolKind::ScopedReplace,
            Self::ExecuteShellCommand => ToolKind::SerenaShell,
        }
    }
}

#[oopsie::oopsie]
pub enum HookError {
    #[oopsie("hook payload is not valid JSON")]
    ParsePayload { source: serde_json::Error },
    #[oopsie("hook payload is not a JSON object")]
    PayloadNotObject,
    #[oopsie("cannot read the current directory")]
    CurrentDir { source: std::io::Error },
    #[oopsie("the current directory is not valid UTF-8")]
    CurrentDirNotUtf8 { source: camino::FromPathBufError },
    #[oopsie("cannot fingerprint the backlog directory")]
    Fingerprint { source: FingerprintError },
    #[oopsie("the backlog check failed")]
    Check { source: BoxError },
    #[oopsie("cannot create the state directory {path}")]
    CreateStateDir {
        path: Utf8PathBuf,
        source: std::io::Error,
    },
    #[oopsie("cannot encode the session state")]
    EncodeState { source: serde_json::Error },
    #[oopsie("cannot write the session state {path}")]
    WriteState {
        path: Utf8PathBuf,
        source: std::io::Error,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny { reason: String },
}

#[derive(Clone, Debug)]
pub struct HookEnv {
    pub project_dir: Option<Utf8PathBuf>,
    pub backlog_path: Option<String>,
    pub pwd: Utf8PathBuf,
    pub tmpdir: Option<Utf8PathBuf>,
}

fn non_empty_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

impl HookEnv {
    pub fn from_process() -> Result<Self, HookError> {
        let pwd = std::env::current_dir().context(hook_oopsies::CurrentDir)?;
        Ok(Self {
            project_dir: non_empty_var(ENV_PROJECT_DIR).map(Utf8PathBuf::from),
            backlog_path: dir::configured_dir_from_env(),
            pwd: Utf8PathBuf::try_from(pwd).context(hook_oopsies::CurrentDirNotUtf8)?,
            tmpdir: non_empty_var(ENV_TMPDIR).map(Utf8PathBuf::from),
        })
    }
}

struct Payload<'a> {
    object: &'a Map<String, Value>,
}

impl<'a> Payload<'a> {
    fn new(payload: &'a Value) -> Result<Self, HookError> {
        payload
            .as_object()
            .map(|object| Self { object })
            .ok_or_else(|| hook_oopsies::PayloadNotObject.build())
    }

    fn text(&self, key: PayloadKey) -> Option<&'a str> {
        self.object.get(key.as_str()).and_then(Value::as_str)
    }

    fn tool_input(&self) -> ToolInput<'a> {
        ToolInput {
            object: self
                .object
                .get(PayloadKey::ToolInput.as_str())
                .and_then(Value::as_object),
        }
    }
}

struct ToolInput<'a> {
    object: Option<&'a Map<String, Value>>,
}

impl<'a> ToolInput<'a> {
    fn value(&self, key: InputKey) -> Option<&'a Value> {
        self.object?.get(key.as_str())
    }

    fn text(&self, key: InputKey) -> &'a str {
        self.value(key).and_then(Value::as_str).unwrap_or("")
    }

    fn written_paths(&self) -> impl Iterator<Item = &'a str> {
        let scalar = SCALAR_PATH_KEYS
            .into_iter()
            .filter_map(|key| self.value(key).and_then(Value::as_str));
        let listed = self
            .value(InputKey::Paths)
            .into_iter()
            .flat_map(|value| match value {
                Value::Array(items) => items.as_slice(),
                single => std::slice::from_ref(single),
            })
            .filter_map(Value::as_str);
        scalar.chain(listed)
    }
}

fn resolve_backlog_dir(payload_cwd: Option<&str>, env: &HookEnv) -> Utf8PathBuf {
    let base = env
        .project_dir
        .as_deref()
        .or(payload_cwd.map(Utf8Path::new))
        .unwrap_or(&env.pwd);
    let dir = backlog_dir(base, env.backlog_path.as_deref());
    real_path(Utf8Path::new(ROOT), dir.as_str())
}

pub fn hook_backlog_dir(payload: &Value, env: &HookEnv) -> Utf8PathBuf {
    let cwd = payload
        .get(PayloadKey::Cwd.as_str())
        .and_then(Value::as_str);
    resolve_backlog_dir(cwd, env)
}

fn deny() -> Decision {
    Decision::Deny {
        reason: DENY_REASON.to_owned(),
    }
}

fn deny_if(hit: bool) -> Decision {
    if hit { deny() } else { Decision::Allow }
}

pub fn hook_pre(payload: &Value, env: &HookEnv) -> Result<Decision, HookError> {
    let payload = Payload::new(payload)?;
    let cwd = payload
        .text(PayloadKey::Cwd)
        .map_or(env.pwd.as_path(), Utf8Path::new);
    let dir = resolve_backlog_dir(payload.text(PayloadKey::Cwd), env);
    let input = payload.tool_input();
    let kind = ToolKind::of(payload.text(PayloadKey::ToolName).unwrap_or(""));
    let decision = match kind {
        ToolKind::ScopedReplace => deny_if(scope_includes_entries(
            cwd,
            &dir,
            input.text(InputKey::RelativePath),
            input.text(InputKey::PathsIncludeGlob),
        )),
        ToolKind::PathWrite => deny_if(
            input
                .written_paths()
                .any(|path| is_entry_path(&dir, &real_path(cwd, path))),
        ),
        ToolKind::Bash => bash_decision(input.text(InputKey::Command), cwd, &dir),
        ToolKind::SerenaShell => {
            let shell_cwd = input.text(InputKey::Cwd);
            if shell_cwd.is_empty() {
                bash_decision(input.text(InputKey::Command), cwd, &dir)
            } else {
                let shell_dir = real_path(cwd, shell_cwd);
                bash_decision(input.text(InputKey::Command), &shell_dir, &dir)
            }
        }
        ToolKind::Passive => Decision::Allow,
    };
    debug!(?decision, "pre-tool-use decision");
    Ok(decision)
}

fn bash_decision(command: &str, cwd: &Utf8Path, dir: &Utf8Path) -> Decision {
    match classify_bash(command, cwd, dir).verb {
        Some(verb) => Decision::Deny {
            reason: format!("{DENY_REASON}. Blocked: `{verb}` on an entry file."),
        },
        None => Decision::Allow,
    }
}

#[derive(Serialize)]
enum HookEvent {
    PreToolUse,
    PostToolUse,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum PermissionDecision {
    Deny,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreOutput<'a> {
    hook_specific_output: PreSpecific<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreSpecific<'a> {
    hook_event_name: HookEvent,
    permission_decision: PermissionDecision,
    permission_decision_reason: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PostOutput<'a> {
    hook_specific_output: PostSpecific<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PostSpecific<'a> {
    hook_event_name: HookEvent,
    additional_context: &'a str,
}

const ENCODE_INVARIANT: &str = "a struct of enums and strings always encodes to JSON";

pub fn pre_output(reason: &str) -> String {
    serde_json::to_string(&PreOutput {
        hook_specific_output: PreSpecific {
            hook_event_name: HookEvent::PreToolUse,
            permission_decision: PermissionDecision::Deny,
            permission_decision_reason: reason,
        },
    })
    .expect(ENCODE_INVARIANT)
}

pub fn post_output(message: &str) -> String {
    serde_json::to_string(&PostOutput {
        hook_specific_output: PostSpecific {
            hook_event_name: HookEvent::PostToolUse,
            additional_context: message,
        },
    })
    .expect(ENCODE_INVARIANT)
}

fn parse_payload(stdin_text: &str) -> Result<Value, HookError> {
    serde_json::from_str(stdin_text).context(hook_oopsies::ParsePayload)
}

pub fn run_pre(stdin_text: &str, env: &HookEnv) -> Result<Option<String>, HookError> {
    let payload = parse_payload(stdin_text)?;
    Ok(match hook_pre(&payload, env)? {
        Decision::Allow => None,
        Decision::Deny { reason } => Some(pre_output(&reason)),
    })
}

pub fn run_post<F>(stdin_text: &str, env: &HookEnv, check: F) -> Result<Option<String>, HookError>
where
    F: FnOnce(&Utf8Path) -> Result<Vec<Finding>, BoxError>,
{
    let payload = parse_payload(stdin_text)?;
    Ok(hook_post(&payload, env, None, check)?.map(|message| post_output(&message)))
}

#[derive(Serialize, Deserialize)]
struct SessionState {
    fingerprint: Fingerprint,
    #[serde(default)]
    violations: Vec<Finding>,
}

fn sanitised_session(session: &str) -> String {
    session
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn state_file(state_dir: &Utf8Path, session: &str) -> Utf8PathBuf {
    state_dir.join(format!(
        "{}.{STATE_FILE_EXTENSION}",
        sanitised_session(session)
    ))
}

fn read_state(file: &Utf8Path) -> Option<SessionState> {
    let text = fs::read_to_string(file).ok()?;
    serde_json::from_str(&text)
        .inspect_err(|error| debug!(%file, %error, "discarding unreadable session state"))
        .ok()
}

fn prune_state(state_dir: &Utf8Path) {
    let Some(cutoff) = SystemTime::now().checked_sub(Duration::from_secs(STATE_MAX_AGE_SECS))
    else {
        return;
    };
    let Ok(entries) = fs::read_dir(state_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry.metadata().is_ok_and(|metadata| {
            metadata.is_file() && metadata.modified().is_ok_and(|modified| modified < cutoff)
        });
        if stale && let Err(error) = fs::remove_file(entry.path()) {
            debug!(path = %entry.path().display(), %error, "cannot prune session state");
        }
    }
}

pub fn hook_post<F>(
    payload: &Value,
    env: &HookEnv,
    state_dir: Option<&Utf8Path>,
    check: F,
) -> Result<Option<String>, HookError>
where
    F: FnOnce(&Utf8Path) -> Result<Vec<Finding>, BoxError>,
{
    let payload = Payload::new(payload)?;
    let dir = resolve_backlog_dir(payload.text(PayloadKey::Cwd), env);
    if !dir.exists() {
        return Ok(None);
    }
    let fingerprint = backlog_fingerprint(&dir).context(hook_oopsies::Fingerprint)?;
    let default_state_dir;
    let state_dir = match state_dir {
        Some(given) => given,
        None => {
            default_state_dir = env
                .tmpdir
                .as_deref()
                .unwrap_or(Utf8Path::new(DEFAULT_TMPDIR))
                .join(STATE_DIR_NAME);
            &default_state_dir
        }
    };
    let file = state_file(
        state_dir,
        payload
            .text(PayloadKey::SessionId)
            .unwrap_or(DEFAULT_SESSION),
    );
    let stored = read_state(&file);
    if stored
        .as_ref()
        .is_some_and(|state| state.fingerprint == fingerprint)
    {
        return Ok(None);
    }
    let mut violations = check(&dir).context(hook_oopsies::Check)?;
    violations.sort_unstable();
    fs::create_dir_all(state_dir).context(hook_oopsies::CreateStateDir { path: state_dir })?;
    if stored.is_none() {
        prune_state(state_dir);
    }
    let state = SessionState {
        fingerprint,
        violations,
    };
    let known = stored.map(|state| state.violations).unwrap_or_default();
    let encoded = serde_json::to_string(&state).context(hook_oopsies::EncodeState)?;
    fs::write(&file, encoded).context(hook_oopsies::WriteState {
        path: file.as_path(),
    })?;
    let violations = state.violations;
    if violations.is_empty() || violations == known {
        return Ok(None);
    }
    let report = violations
        .iter()
        .map(|finding| format!("- {}: {}", finding.place, finding.message))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Some(format!(
        "The backlog check reports:\n{report}\n{POST_GUIDANCE}"
    )))
}
