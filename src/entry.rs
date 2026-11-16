use std::collections::HashSet;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

pub const PRIORITY_MIN: i64 = 1;
pub const PRIORITY_MAX: i64 = 5;
pub const REF_PREFIX: &str = "refs/backlog/";
pub(crate) const ID_PATTERN: &str = r"^[A-Za-z0-9_][A-Za-z0-9_-]*$";
pub(crate) const COMMIT_PATTERN: &str = "^([0-9a-f]{40}|[0-9a-f]{64})$";
const SEAL_PATTERN: &str = "^[0-9a-f]{64}$";
const LOCATION_SPEC_PATTERN: &str = r"^(?<path>.*):(?<start>\d+)(?:-(?<end>\d+))?$";

static ID_SHAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(ID_PATTERN).expect("constant pattern is valid"));
static COMMIT_SHAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(COMMIT_PATTERN).expect("constant pattern is valid"));
pub(crate) static SEAL_SHAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(SEAL_PATTERN).expect("constant pattern is valid"));
static LOCATION_SPEC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(LOCATION_SPEC_PATTERN).expect("constant pattern is valid"));

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryId(String);

impl EntryId {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_valid(&self) -> bool {
        ID_SHAPE.is_match(&self.0)
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for EntryId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdSet(HashSet<EntryId>);

impl IdSet {
    pub fn contains(&self, id: &EntryId) -> bool {
        self.0.contains(id)
    }
}

impl FromIterator<EntryId> for IdSet {
    fn from_iter<I: IntoIterator<Item = EntryId>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CommitSha(String);

impl CommitSha {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_full(&self) -> bool {
        COMMIT_SHAPE.is_match(&self.0)
    }

    pub fn short(&self) -> &str {
        self.0.get(..SHORT_SHA).unwrap_or(&self.0)
    }
}

pub const SHORT_SHA: usize = 8;

impl fmt::Display for CommitSha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn is_full_commit(text: &str) -> bool {
    COMMIT_SHAPE.is_match(text)
}

pub fn is_valid_id(text: &str) -> bool {
    ID_SHAPE.is_match(text)
}

pub fn entry_ref(id: &str, commit: &str) -> String {
    format!("{REF_PREFIX}{id}/{commit}")
}

pub fn id_ref(id: &str) -> String {
    format!("{REF_PREFIX}{id}")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
}

impl Location {
    pub fn parse(spec: &str) -> Self {
        let plain = || Self {
            path: spec.to_owned(),
            start: None,
            end: None,
        };
        let Some(captures) = LOCATION_SPEC.captures(spec) else {
            return plain();
        };
        let Ok(start) = captures["start"].parse::<u64>() else {
            return plain();
        };
        let end = match captures.name("end").map(|m| m.as_str().parse::<u64>()) {
            None => None,
            Some(Ok(end)) => Some(end),
            Some(Err(_)) => return plain(),
        };
        Self {
            path: captures["path"].to_owned(),
            start: Some(start),
            end,
        }
    }

    pub fn display(&self) -> String {
        match (self.start, self.end) {
            (None, _) => self.path.clone(),
            (Some(start), None) => format!("{}:{start}", self.path),
            (Some(start), Some(end)) => format!("{}:{start}-{end}", self.path),
        }
    }

    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.path.is_empty() {
            problems.push("path must be a non-empty string".to_owned());
        }
        if self.start == Some(0) {
            problems.push("start must be an int >= 1 or null".to_owned());
        }
        if self.end.is_some() && self.start.is_none() {
            problems.push("end requires start".to_owned());
        }
        if let (Some(start), Some(end)) = (self.start, self.end) {
            if start > end {
                problems.push("start must be <= end".to_owned());
            }
        }
        problems
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}
