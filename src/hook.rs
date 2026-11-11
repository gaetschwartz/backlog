use std::fs;
use std::process::Command;
use std::time::{Duration, SystemTime};

use camino::{Utf8Path, Utf8PathBuf};
use oopsie::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tracing::debug;

use crate::check::Finding;
use crate::dir::{self, discover_backlog_dir};
use crate::fingerprint::{Fingerprint, FingerprintError, backlog_fingerprint};
use crate::guard::backlogs::Backlogs;
use crate::guard::{
    Verdict, classify_bash, named_enum, powershell, real_path, scope_includes_entries,
};

pub const DENY_REASON: &str = "backlog entries are sealed: change them only with `backlog create`, `backlog edit <id>`, `backlog resolve <id>`, `backlog reopen <id>` or `backlog rm <id>`; never edit an entry file directly and never recompute a seal";
pub const POST_GUIDANCE: &str = "This is advisory: no tool call failed because of it, and `backlog ...` keeps working. `backlog check` prints the full report. For a damaged or missing entry file, restore it with `git restore <file>`, then redo the change through `backlog create|edit|resolve|reopen|rm`. A message that only names a pin ref is repaired with `backlog repair-refs` (missing ref) or `backlog gc-refs` (stale ref). Never recompute a seal, and never run `backlog edit <id> --adopt` unless the user asks.";

const ENV_PROJECT_DIR: &str = "CLAUDE_PROJECT_DIR";
const TEMP_STATE_DIR_NAME: &str = "backlog-hooks";
const GIT_STATE_PARENT: &str = "backlog";
const GIT_STATE_DIR_NAME: &str = "hook-state";
const STATE_FILE_EXTENSION: &str = "json";
const DEFAULT_SESSION: &str = "default";
const STATE_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
const MCP_PREFIX: &str = "mcp__";
const MCP_SEPARATOR: &str = "__";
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
        Source = "source",
        Destination = "destination",
        PathsIncludeGlob = "paths_include_glob",
        Command = "command",
        Cwd = "cwd",
        Mode = "mode",
    }
}

const SCALAR_PATH_KEYS: [InputKey; 6] = [
    InputKey::FilePath,
    InputKey::NotebookPath,
    InputKey::RelativePath,
    InputKey::Path,
    InputKey::Source,
    InputKey::Destination,
];

named_enum! {
    enum PlainTool {
        Edit = "Edit",
        Write = "Write",
        MultiEdit = "MultiEdit",
        NotebookEdit = "NotebookEdit",
        Bash = "Bash",
        PowerShell = "PowerShell",
    }
}

named_enum! {
    enum WriteVerb {
        Write = "write",
        Create = "create",
        Edit = "edit",
        Replace = "replace",
        Insert = "insert",
        Delete = "delete",
        Remove = "remove",
        Move = "move",
        Rename = "rename",
        Patch = "patch",
        Append = "append",
        Save = "save",
        Overwrite = "overwrite",
        Truncate = "truncate",
        Copy = "copy",
        Touch = "touch",
        Update = "update",
        Download = "download",
    }
}

named_enum! {
    enum WriteWord {
        Set = "set",
    }
}

named_enum! {
    enum ReadVerb {
        Read = "read",
        Get = "get",
        List = "list",
        Find = "find",
        Search = "search",
        View = "view",
        Show = "show",
        Info = "info",
        Stat = "stat",
        Query = "query",
        Fetch = "fetch",
        Open = "open",
        Grep = "grep",
        Glob = "glob",
        Describe = "describe",
        Check = "check",
        Diagnostics = "diagnostics",
        Resolve = "resolve",
        Tree = "tree",
        Inspect = "inspect",
        Analyze = "analyze",
        Display = "display",
        Preview = "preview",
        Upload = "upload",
        Attach = "attach",
        Screenshot = "screenshot",
    }
}

named_enum! {
    enum ScopedTool {
        ReplaceInFiles = "replace_in_files",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolKind {
    PathWrite,
    ScopedReplace,
    Passive,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Posix,
    PowerShell,
    Unknown,
}

#[derive(Clone, Copy)]
struct Tool {
    kind: ToolKind,
    dialect: Dialect,
}

fn names_a_write(tool: &str) -> bool {
    let lowered = tool.to_lowercase();
    WriteVerb::ALL
        .iter()
        .any(|verb| lowered.contains(verb.as_str()))
        || lowered
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| WriteWord::parse(word).is_some())
}

fn starts_with_a_read_verb(word: &str) -> bool {
    let lowered = word.to_lowercase();
    ReadVerb::ALL
        .iter()
        .any(|verb| lowered.starts_with(verb.as_str()))
}

fn names_a_read(tool: &str) -> bool {
    tool.split(|c: char| !c.is_ascii_alphanumeric())
        .any(starts_with_a_read_verb)
}

fn mcp_dialect(tool: &str) -> Dialect {
    let lowered = tool.to_lowercase();
    if lowered.contains("powershell") {
        Dialect::PowerShell
    } else if lowered.contains("bash") || lowered.contains("shell") {
        Dialect::Posix
    } else {
        Dialect::Unknown
    }
}

impl Tool {
    fn of(name: &str) -> Self {
        if let Some(plain) = PlainTool::parse(name) {
            return match plain {
                PlainTool::Edit
                | PlainTool::Write
                | PlainTool::MultiEdit
                | PlainTool::NotebookEdit => Self {
                    kind: ToolKind::PathWrite,
                    dialect: Dialect::Unknown,
                },
                PlainTool::Bash => Self {
                    kind: ToolKind::Passive,
                    dialect: Dialect::Posix,
                },
                PlainTool::PowerShell => Self {
                    kind: ToolKind::Passive,
                    dialect: Dialect::PowerShell,
                },
            };
        }
        let Some((_, tool)) = name
            .strip_prefix(MCP_PREFIX)
            .and_then(|rest| rest.split_once(MCP_SEPARATOR))
        else {
            return Self {
                kind: ToolKind::Passive,
                dialect: Dialect::Unknown,
            };
        };
        let kind = if ScopedTool::parse(tool).is_some() {
            ToolKind::ScopedReplace
        } else if names_a_write(tool) || !names_a_read(tool) {
            ToolKind::PathWrite
        } else {
            ToolKind::Passive
        };
        Self {
            kind,
            dialect: mcp_dialect(tool),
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
    #[oopsie("the temporary directory is not valid UTF-8")]
    TempDirNotUtf8 { source: camino::FromPathBufError },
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
    #[oopsie("cannot encode the hook output")]
    EncodeOutput { source: serde_json::Error },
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
    Ask { reason: String },
}

#[derive(Clone, Debug)]
pub struct HookEnv {
    pub project_dir: Option<Utf8PathBuf>,
    pub backlog_path: Option<String>,
    pub pwd: Utf8PathBuf,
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

    fn command(&self) -> Option<&'a str> {
        Some(self.text(InputKey::Command)).filter(|command| !command.is_empty())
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

struct Call<'a> {
    tool: Tool,
    input: ToolInput<'a>,
    command: Option<&'a str>,
    paths: Vec<&'a str>,
}

impl<'a> Call<'a> {
    fn of(payload: &Payload<'a>) -> Self {
        let tool = Tool::of(payload.text(PayloadKey::ToolName).unwrap_or(""));
        let input = payload.tool_input();
        let paths = match tool.kind {
            ToolKind::PathWrite if !starts_with_a_read_verb(input.text(InputKey::Mode)) => {
                input.written_paths().collect()
            }
            ToolKind::PathWrite | ToolKind::ScopedReplace | ToolKind::Passive => Vec::new(),
        };
        Self {
            tool,
            command: input.command(),
            input,
            paths,
        }
    }

    fn is_inert(&self) -> bool {
        self.command.is_none() && self.paths.is_empty() && self.tool.kind != ToolKind::ScopedReplace
    }
}

pub fn pre_is_inert(payload: &Value) -> bool {
    Payload::new(payload).is_ok_and(|payload| Call::of(&payload).is_inert())
}

fn start_dirs<'a>(cwd: &'a Utf8Path, env: &'a HookEnv) -> impl Iterator<Item = &'a Utf8Path> {
    [Some(cwd), env.project_dir.as_deref()]
        .into_iter()
        .flatten()
}

fn discovered_dirs<'a>(
    cwd: &'a Utf8Path,
    env: &'a HookEnv,
) -> impl Iterator<Item = Utf8PathBuf> + 'a {
    start_dirs(cwd, env)
        .filter_map(|start| discover_backlog_dir(start, env.backlog_path.as_deref()))
        .map(|dir| real_path(Utf8Path::new(ROOT), dir.as_str()))
}

fn payload_cwd<'a>(payload: &Payload<'a>, env: &'a HookEnv) -> &'a Utf8Path {
    payload
        .text(PayloadKey::Cwd)
        .map_or(env.pwd.as_path(), Utf8Path::new)
}

pub fn hook_backlog_dir(payload: &Value, env: &HookEnv) -> Option<Utf8PathBuf> {
    let payload = Payload::new(payload).ok()?;
    discovered_dirs(payload_cwd(&payload, env), env).find(|dir| dir.exists())
}

fn deny() -> Decision {
    Decision::Deny {
        reason: DENY_REASON.to_owned(),
    }
}

fn command_decision(
    command: &str,
    dialect: Dialect,
    cwd: &Utf8Path,
    backlogs: &Backlogs,
) -> Decision {
    let verdict = match dialect {
        Dialect::Posix => classify_bash(command, cwd, backlogs),
        Dialect::PowerShell => powershell::classify(command, cwd, backlogs),
        Dialect::Unknown => {
            classify_bash(command, cwd, backlogs).or(powershell::classify(command, cwd, backlogs))
        }
    };
    match verdict {
        Verdict::Allow => Decision::Allow,
        Verdict::Deny(verb) => Decision::Deny {
            reason: format!("{DENY_REASON}. Blocked: `{verb}` on an entry file."),
        },
        Verdict::Ask(reseal) => Decision::Ask {
            reason: reseal.reason().to_owned(),
        },
    }
}

fn merge_decisions(first: Decision, second: Decision) -> Decision {
    if matches!(first, Decision::Deny { .. }) {
        first
    } else if matches!(second, Decision::Deny { .. }) || matches!(first, Decision::Allow) {
        second
    } else {
        first
    }
}

pub fn hook_pre(payload: &Value, env: &HookEnv) -> Result<Decision, HookError> {
    let payload = Payload::new(payload)?;
    let call = Call::of(&payload);
    if call.is_inert() {
        return Ok(Decision::Allow);
    }
    let cwd = payload_cwd(&payload, env);
    let backlogs = Backlogs::new(discovered_dirs(cwd, env));
    let mut decision = Decision::Allow;
    if call
        .paths
        .iter()
        .any(|path| backlogs.is_entry(&real_path(cwd, path)))
    {
        decision = deny();
    }
    if call.tool.kind == ToolKind::ScopedReplace
        && backlogs.dirs().iter().any(|dir| {
            scope_includes_entries(
                cwd,
                dir,
                call.input.text(InputKey::RelativePath),
                call.input.text(InputKey::PathsIncludeGlob),
            )
        })
    {
        decision = deny();
    }
    if let Some(command) = call.command {
        let shell_cwd = call.input.text(InputKey::Cwd);
        let command_cwd = if shell_cwd.is_empty() {
            cwd.to_path_buf()
        } else {
            real_path(cwd, shell_cwd)
        };
        decision = merge_decisions(
            decision,
            command_decision(command, call.tool.dialect, &command_cwd, &backlogs),
        );
    }
    debug!(?decision, "pre-tool-use decision");
    Ok(decision)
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
    Ask,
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

pub fn pre_output(decision: &Decision) -> Result<Option<String>, HookError> {
    let (permission_decision, reason) = match decision {
        Decision::Allow => return Ok(None),
        Decision::Deny { reason } => (PermissionDecision::Deny, reason),
        Decision::Ask { reason } => (PermissionDecision::Ask, reason),
    };
    serde_json::to_string(&PreOutput {
        hook_specific_output: PreSpecific {
            hook_event_name: HookEvent::PreToolUse,
            permission_decision,
            permission_decision_reason: reason,
        },
    })
    .map(Some)
    .context(hook_oopsies::EncodeOutput)
}

pub fn post_output(message: &str) -> Result<String, HookError> {
    serde_json::to_string(&PostOutput {
        hook_specific_output: PostSpecific {
            hook_event_name: HookEvent::PostToolUse,
            additional_context: message,
        },
    })
    .context(hook_oopsies::EncodeOutput)
}

fn parse_payload(stdin_text: &str) -> Result<Value, HookError> {
    serde_json::from_str(stdin_text).context(hook_oopsies::ParsePayload)
}

pub fn run_pre(stdin_text: &str, env: &HookEnv) -> Result<Option<String>, HookError> {
    let payload = parse_payload(stdin_text)?;
    pre_output(&hook_pre(&payload, env)?)
}

pub fn run_post<F>(stdin_text: &str, env: &HookEnv, check: F) -> Result<Option<String>, HookError>
where
    F: FnOnce(&Utf8Path) -> Result<Vec<Finding>, BoxError>,
{
    let payload = parse_payload(stdin_text)?;
    hook_post(&payload, env, None, check)?
        .map(|message| post_output(&message))
        .transpose()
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

fn git_common_dir(dir: &Utf8Path) -> Option<Utf8PathBuf> {
    let output = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(dir)
        .output()
        .inspect_err(|error| debug!(%dir, %error, "cannot run git for the hook state"))
        .ok()?;
    if !output.status.success() {
        debug!(%dir, "git does not know the backlog directory; using the temporary state directory");
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    Some(Utf8PathBuf::from(text.trim())).filter(|reported| reported.is_absolute())
}

fn default_state_dir(dir: &Utf8Path) -> Result<Utf8PathBuf, HookError> {
    if let Some(common) = git_common_dir(dir) {
        return Ok(common.join(GIT_STATE_PARENT).join(GIT_STATE_DIR_NAME));
    }
    let temp = Utf8PathBuf::try_from(std::env::temp_dir()).context(hook_oopsies::TempDirNotUtf8)?;
    Ok(temp.join(TEMP_STATE_DIR_NAME))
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
    let Some(dir) = discovered_dirs(payload_cwd(&payload, env), env).find(|dir| dir.exists())
    else {
        return Ok(None);
    };
    let fingerprint = backlog_fingerprint(&dir).context(hook_oopsies::Fingerprint)?;
    let default_dir;
    let state_dir = match state_dir {
        Some(given) => given,
        None => {
            default_dir = default_state_dir(&dir)?;
            &default_dir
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
