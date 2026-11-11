use std::io;

use camino::Utf8PathBuf;

use crate::conflict::Conflict;

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

pub const MIGRATE_HINT: &str =
    "run `backlog migrate` once to convert them to one ref per pinned commit";
pub const ID_HINT: &str = "ids are letters, digits, `_` and `-`, and do not start with `-`";
pub const CHECK_HINT: &str = "run `check` for details";
pub const SEAL_GUIDANCE: &str = "entries are changed only through `backlog create|edit|resolve|reopen|rm`; agents must never recompute a seal or run `--adopt` unless the user asks; if the user hand-edited, they run `backlog edit <id> --adopt`";

#[oopsie::oopsie]
pub enum GitError {
    #[oopsie("cannot run git")]
    Spawn { source: io::Error },
    #[oopsie("git {args} failed")]
    Failed { args: String, stderr: String },
}

#[oopsie::oopsie]
pub enum Error {
    #[oopsie("{dir} is not inside a git repository")]
    NotARepository { dir: Utf8PathBuf, stderr: String },
    #[oopsie("the repository has no commits")]
    NoCommits,
    #[oopsie("invalid id {id}")]
    InvalidId { id: String },
    #[oopsie("unknown id {id}")]
    UnknownId { id: String },
    #[oopsie("{prefix} matches {matches}; give more characters")]
    AmbiguousId { prefix: String, matches: String },
    #[oopsie("{prefix}: id prefixes need at least {min} characters")]
    IdPrefixTooShort { prefix: String, min: usize },
    #[oopsie(
        "no backlog found from {cwd} (looked for backlog/.config.toml or .backlog.toml upward)"
    )]
    NoBacklog { cwd: Utf8PathBuf },
    #[oopsie(
        "no backlog found from {cwd} (looked for backlog/.config.toml or .backlog.toml upward; not inside a git repository)"
    )]
    NoBacklogOutsideGit { cwd: Utf8PathBuf },
    #[oopsie("skipped {count} file(s) that are not usable entries: {files}")]
    UnsupportedEntries { count: usize, files: String },
    #[oopsie("{id}.toml is not a usable entry")]
    NotUsable { id: String },
    #[oopsie("{id} is not an entry file")]
    NotAnEntryFile { id: String },
    #[oopsie("{conflict}")]
    MergeConflict { conflict: Conflict },
    #[oopsie("backlog directory {dir} does not exist")]
    MissingDirectory { dir: Utf8PathBuf },
    #[oopsie("missing {path}")]
    MissingConfig { path: Utf8PathBuf },
    #[oopsie("cannot parse {label}")]
    ConfigParse {
        label: String,
        source: toml::de::Error,
    },
    #[oopsie("cannot write the config")]
    ConfigWrite { source: toml::ser::Error },
    #[oopsie("cannot rewrite the config")]
    ConfigRewrite { source: toml_edit::TomlError },
    #[oopsie("invalid {label}")]
    ConfigInvalid {
        label: String,
        problems: Vec<String>,
    },
    #[oopsie("this repository requires backlog {required} or later, this is {current}")]
    TooOld { required: String, current: String },
    #[oopsie("legacy pin refs exist: {refs}")]
    LegacyRefs { refs: String },
    #[oopsie("entry {id} fails its seal")]
    SealMismatch { id: String },
    #[oopsie("nothing to edit")]
    NothingToEdit,
    #[oopsie("cannot create the entry")]
    CannotCreate { problems: Vec<String> },
    #[oopsie("cannot edit the entry")]
    CannotEdit { problems: Vec<String> },
    #[oopsie("cannot adopt {id}: the file is left untouched")]
    CannotAdopt { id: String, problems: Vec<String> },
    #[oopsie(
        "cannot change {id}: it is invalid, so it would be sealed as is; fix it with `backlog edit {id}`"
    )]
    CannotReseal { id: String, problems: Vec<String> },
    #[oopsie("cannot parse {id}.toml")]
    EntryParse { id: String, source: toml::de::Error },
    #[oopsie("cannot write the entry")]
    EntryWrite { source: toml::ser::Error },
    #[oopsie("already recorded as {id} (P{priority}); nothing created")]
    AlreadyRecorded { id: String, priority: i64 },
    #[oopsie("entry {id} already exists")]
    AlreadyExists { id: String },
    #[oopsie("entry {id} is locked by process {holder}")]
    Locked {
        id: String,
        holder: String,
        lock: Utf8PathBuf,
    },
    #[oopsie("{message}")]
    Usage {
        message: String,
        help: Option<String>,
    },
    #[oopsie("cannot sort by '{field}'")]
    SortField { field: String, allowed: String },
    #[oopsie("invalid date or duration '{value}'")]
    InvalidTime { value: String },
    #[oopsie("invalid regular expression")]
    InvalidRegex { source: regex::Error },
    #[oopsie("{path}: input/output error")]
    Io {
        path: Utf8PathBuf,
        source: io::Error,
    },
    #[oopsie("git failed")]
    Git { source: GitError },
    #[oopsie("cannot serialize json")]
    Json { source: serde_json::Error },
    #[oopsie("{message}")]
    Install {
        message: String,
        help: Option<String>,
    },
    #[oopsie("{label}")]
    Command {
        label: String,
        hints: Vec<String>,
        source: BoxError,
    },
}

pub trait Hint {
    fn hints(&self) -> Vec<String>;
}

impl Error {
    pub fn wrap<E>(label: impl Into<String>, source: E) -> Self
    where
        E: Hint + std::error::Error + Send + Sync + 'static,
    {
        Self::Command {
            label: label.into(),
            hints: source.hints(),
            source: Box::new(source),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage {
            message: message.into(),
            help: None,
        }
    }

    pub fn usage_with_help(message: impl Into<String>, help: impl Into<String>) -> Self {
        Self::Usage {
            message: message.into(),
            help: Some(help.into()),
        }
    }

    pub fn help(&self) -> Vec<String> {
        match self {
            Self::NotARepository { stderr, .. } => non_empty_trimmed(stderr),
            Self::InvalidId { .. } => vec![ID_HINT.to_owned()],
            Self::NotUsable { .. } => vec![CHECK_HINT.to_owned()],
            Self::NotAnEntryFile { id } => vec![
                CHECK_HINT.to_owned(),
                format!("use backlog rm --force {id} to delete it"),
            ],
            Self::AlreadyRecorded { .. } => {
                vec!["pass --allow-duplicate to create it anyway".to_owned()]
            }
            Self::MissingDirectory { .. } => vec![format!(
                "create it, or point {} at it",
                crate::dir::ENV_PATH
            )],
            Self::MissingConfig { .. } => {
                vec![
                    "create it with `backlog init`, e.g. `backlog init --tags ingest,pipeline`"
                        .to_owned(),
                ]
            }
            Self::ConfigInvalid { problems, .. } => vec![problems.join("; ")],
            Self::TooOld { .. } => {
                vec!["run `backlog self update` or reinstall from the release page".to_owned()]
            }
            Self::NoBacklog { .. } | Self::NoBacklogOutsideGit { .. } => {
                vec!["run backlog init in the repository root".to_owned()]
            }
            Self::UnsupportedEntries { .. } => {
                vec![
                    CHECK_HINT.to_owned(),
                    "run `backlog self update`".to_owned(),
                ]
            }
            Self::AmbiguousId { .. } | Self::IdPrefixTooShort { .. } => Vec::new(),
            Self::LegacyRefs { .. } => vec![MIGRATE_HINT.to_owned()],
            Self::SealMismatch { .. } => vec![SEAL_GUIDANCE.to_owned()],
            Self::CannotCreate { problems }
            | Self::CannotEdit { problems }
            | Self::CannotAdopt { problems, .. }
            | Self::CannotReseal { problems, .. } => problems.clone(),
            Self::Locked { lock, .. } => vec![format!(
                "another command is changing it; retry in a moment, or delete {lock} if no such command is running"
            )],
            Self::Usage { help, .. } | Self::Install { help, .. } => help.iter().cloned().collect(),
            Self::Command { hints, .. } => hints.clone(),
            Self::SortField { allowed, .. } => vec![format!("allowed: {allowed}")],
            Self::Git {
                source: GitError::Failed { stderr, .. },
            } => non_empty_trimmed(stderr),
            Self::NoCommits
            | Self::UnknownId { .. }
            | Self::ConfigParse { .. }
            | Self::NothingToEdit
            | Self::EntryParse { .. }
            | Self::EntryWrite { .. }
            | Self::ConfigWrite { .. }
            | Self::ConfigRewrite { .. }
            | Self::AlreadyExists { .. }
            | Self::InvalidTime { .. }
            | Self::InvalidRegex { .. }
            | Self::Io { .. }
            | Self::Git { .. }
            | Self::Json { .. }
            | Self::MergeConflict { .. } => Vec::new(),
        }
    }
}

fn non_empty_trimmed(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        Vec::new()
    } else {
        vec![trimmed.to_owned()]
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
