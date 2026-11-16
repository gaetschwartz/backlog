use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::LATEST;
use crate::entry::{
    COMMIT_PATTERN, CommitSha, EntryId, ID_PATTERN, IdSet, Location, PRIORITY_MAX, PRIORITY_MIN,
    SEAL_SHAPE, hex,
};
use crate::error::SEAL_GUIDANCE;
use crate::vocab::{Vocabulary, tag_problem};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Open,
    Resolved,
}

impl Status {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub resolved: Timestamp,
    pub resolved_at_commit: CommitSha,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "EntryFile", into = "EntryFile")]
pub struct Entry {
    pub schema: u32,
    pub id: EntryId,
    pub added: Timestamp,
    pub added_at_commit: CommitSha,
    pub tags: Vec<String>,
    pub priority: i64,
    pub note: String,
    pub blocked_by: Vec<EntryId>,
    pub seal: String,
    pub locations: Vec<Location>,
    pub resolution: Option<Resolution>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryFile {
    schema: u32,
    id: EntryId,
    added: Timestamp,
    added_at_commit: CommitSha,
    #[serde(default)]
    tags: Vec<String>,
    priority: i64,
    note: String,
    #[serde(default)]
    blocked_by: Vec<EntryId>,
    #[serde(default)]
    status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved_at_commit: Option<CommitSha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolution: Option<String>,
    #[serde(default)]
    seal: String,
    #[serde(default)]
    locations: Vec<Location>,
}

impl TryFrom<EntryFile> for Entry {
    type Error = &'static str;

    fn try_from(file: EntryFile) -> Result<Self, Self::Error> {
        let resolution = match (file.status, file.resolved, file.resolved_at_commit) {
            (Status::Open, None, None) if file.resolution.is_none() => None,
            (Status::Open, _, _) => {
                return Err(
                    "an open entry cannot carry resolved, resolved_at_commit or resolution",
                );
            }
            (Status::Resolved, Some(resolved), Some(resolved_at_commit)) => Some(Resolution {
                resolved,
                resolved_at_commit,
                note: file.resolution,
            }),
            (Status::Resolved, _, _) => {
                return Err("a resolved entry requires resolved and resolved_at_commit");
            }
        };
        Ok(Self {
            schema: file.schema,
            id: file.id,
            added: file.added,
            added_at_commit: file.added_at_commit,
            tags: file.tags,
            priority: file.priority,
            note: file.note,
            blocked_by: file.blocked_by,
            seal: file.seal,
            locations: file.locations,
            resolution,
        })
    }
}

impl From<Entry> for EntryFile {
    fn from(entry: Entry) -> Self {
        let (status, resolved, resolved_at_commit, resolution) = match entry.resolution {
            None => (Status::Open, None, None, None),
            Some(r) => (
                Status::Resolved,
                Some(r.resolved),
                Some(r.resolved_at_commit),
                r.note,
            ),
        };
        Self {
            schema: entry.schema,
            id: entry.id,
            added: entry.added,
            added_at_commit: entry.added_at_commit,
            tags: entry.tags,
            priority: entry.priority,
            note: entry.note,
            blocked_by: entry.blocked_by,
            status,
            resolved,
            resolved_at_commit,
            resolution,
            seal: entry.seal,
            locations: entry.locations,
        }
    }
}

#[derive(Serialize)]
struct Sealed<'a> {
    schema: u32,
    id: &'a EntryId,
    added: String,
    added_at_commit: &'a CommitSha,
    tags: &'a [String],
    priority: i64,
    locations: &'a [Location],
    note: &'a str,
    blocked_by: &'a [EntryId],
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_at_commit: Option<&'a CommitSha>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolution: Option<&'a str>,
}

pub struct Validation<'a> {
    pub vocabulary: Option<&'a Vocabulary>,
    pub tags_required: usize,
    pub ids: Option<&'a IdSet>,
    pub ignore_seal: bool,
}

impl Entry {
    pub fn status(&self) -> Status {
        if self.resolution.is_some() {
            Status::Resolved
        } else {
            Status::Open
        }
    }

    pub fn compute_seal(&self) -> String {
        let resolution = self.resolution.as_ref();
        let sealed = Sealed {
            schema: self.schema,
            id: &self.id,
            added: self.added.to_string(),
            added_at_commit: &self.added_at_commit,
            tags: &self.tags,
            priority: self.priority,
            locations: &self.locations,
            note: &self.note,
            blocked_by: &self.blocked_by,
            status: self.status(),
            resolved: resolution.map(|r| r.resolved.to_string()),
            resolved_at_commit: resolution.map(|r| &r.resolved_at_commit),
            resolution: resolution.and_then(|r| r.note.as_deref()),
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
        if self.schema != LATEST {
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
        if let Some(resolution) = &self.resolution
            && !resolution.resolved_at_commit.is_full()
        {
            problems.push(format!(
                "resolved_at_commit: must match {COMMIT_PATTERN}, got {:?}",
                resolution.resolved_at_commit.as_str()
            ));
        }
        for (index, tag) in self.tags.iter().enumerate() {
            if let Some(problem) = tag_problem(tag) {
                problems.push(format!("tags: {problem}"));
            } else if options.vocabulary.is_some_and(|v| !v.contains(tag)) {
                problems.push(format!("tags: {}", crate::vocab::unlisted_problem(tag)));
            }
            if self.tags[..index].contains(tag) {
                problems.push(format!("tags: duplicate tag {tag:?}"));
            }
        }
        if self.tags.len() < options.tags_required {
            problems.push(format!(
                "tags: at least {} required, got {}",
                options.tags_required,
                self.tags.len()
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
