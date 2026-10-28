use std::fmt;
use std::sync::LazyLock;

use jiff::Timestamp;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::SEAL_GUIDANCE;

pub const SCHEMA: u32 = 1;
pub const PRIORITY_MIN: i64 = 1;
pub const PRIORITY_MAX: i64 = 5;
pub const REF_PREFIX: &str = "refs/backlog/";
const ID_PATTERN: &str = r"^[A-Za-z0-9_][A-Za-z0-9_-]*$";
const COMMIT_PATTERN: &str = "^([0-9a-f]{40}|[0-9a-f]{64})$";
const SEAL_PATTERN: &str = "^[0-9a-f]{64}$";
const LOCATION_SPEC_PATTERN: &str = r"^(?<path>.*):(?<start>\d+)(?:-(?<end>\d+))?$";

static ID_SHAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(ID_PATTERN).expect("constant pattern is valid"));
static COMMIT_SHAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(COMMIT_PATTERN).expect("constant pattern is valid"));
static SEAL_SHAPE: LazyLock<Regex> =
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub schema: u32,
    pub id: EntryId,
    pub added: Timestamp,
    pub added_at_commit: CommitSha,
    pub area: String,
    pub priority: i64,
    pub note: String,
    #[serde(default)]
    pub blocked_by: Vec<EntryId>,
    #[serde(default)]
    pub seal: String,
    #[serde(default)]
    pub locations: Vec<Location>,
}

#[derive(Serialize)]
struct Sealed<'a> {
    schema: u32,
    id: &'a EntryId,
    added: String,
    added_at_commit: &'a CommitSha,
    area: &'a str,
    priority: i64,
    locations: &'a [Location],
    note: &'a str,
    blocked_by: &'a [EntryId],
}

pub struct Validation<'a> {
    pub areas: Option<&'a [String]>,
    pub ids: Option<&'a [EntryId]>,
    pub ignore_seal: bool,
}

impl Entry {
    pub fn compute_seal(&self) -> String {
        let sealed = Sealed {
            schema: self.schema,
            id: &self.id,
            added: self.added.to_string(),
            added_at_commit: &self.added_at_commit,
            area: &self.area,
            priority: self.priority,
            locations: &self.locations,
            note: &self.note,
            blocked_by: &self.blocked_by,
        };
        let json = serde_json::to_string(&sealed).unwrap_or_default();
        hex(&Sha256::digest(json.as_bytes()))
    }

    pub fn seal_valid(&self) -> bool {
        self.seal == self.compute_seal()
    }

    pub fn sealed(mut self) -> Self {
        self.seal = self.compute_seal();
        self
    }

    pub fn validate(&self, options: &Validation<'_>) -> Vec<String> {
        let mut problems = Vec::new();
        if self.schema != SCHEMA {
            problems.push(format!("schema: unknown schema {}", self.schema));
        }
        if !self.id.is_valid() {
            problems.push(format!(
                "id: must match {ID_PATTERN}, got {:?}",
                self.id.as_str()
            ));
        }
        if !self.added_at_commit.is_full() {
            problems.push(format!(
                "added_at_commit: must match {COMMIT_PATTERN}, got {:?}",
                self.added_at_commit.as_str()
            ));
        }
        if self.area.is_empty() {
            problems.push("area: must be a non-empty string".to_owned());
        } else if options
            .areas
            .is_some_and(|areas| !areas.contains(&self.area))
        {
            problems.push(format!(
                "area: {} is not in the configured areas",
                self.area
            ));
        }
        if !(PRIORITY_MIN..=PRIORITY_MAX).contains(&self.priority) {
            problems.push(format!(
                "priority: must be an int in {PRIORITY_MIN}..{PRIORITY_MAX}, got {}",
                self.priority
            ));
        }
        for (index, location) in self.locations.iter().enumerate() {
            for problem in location.problems() {
                problems.push(format!("locations[{index}]: {problem}"));
            }
        }
        if self.note.trim().is_empty() {
            problems.push("note: must be a non-empty string".to_owned());
        }
        for blocker in &self.blocked_by {
            if !blocker.is_valid() {
                problems.push(format!("blocked_by: invalid id {:?}", blocker.as_str()));
            }
            if *blocker == self.id {
                problems.push("blocked_by: an entry cannot block itself".to_owned());
            }
            if options.ids.is_some_and(|ids| !ids.contains(blocker)) {
                problems.push(format!("blocked_by: unknown id {blocker}"));
            }
        }
        if !options.ignore_seal {
            if self.seal.is_empty() {
                problems.push(format!("seal: missing; {SEAL_GUIDANCE}"));
            } else if !SEAL_SHAPE.is_match(&self.seal) || !self.seal_valid() {
                problems.push(format!("seal: does not match the content; {SEAL_GUIDANCE}"));
            }
        }
        problems
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}
