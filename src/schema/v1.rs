use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::LATEST;
use super::v2::Entry;
use crate::entry::{CommitSha, EntryId, Location, hex};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryV1 {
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

impl EntryV1 {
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

    pub fn upgrade(self) -> Entry {
        Entry {
            schema: LATEST,
            id: self.id,
            added: self.added,
            added_at_commit: self.added_at_commit,
            tags: if self.area.is_empty() {
                Vec::new()
            } else {
                vec![self.area.to_lowercase()]
            },
            priority: self.priority,
            note: self.note,
            blocked_by: self.blocked_by,
            seal: self.seal,
            locations: self.locations,
            resolution: None,
        }
    }
}
