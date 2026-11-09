use jiff::Timestamp;
use nu_protocol::{Record, Value};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::entry::{CommitSha, EntryId, Location};
use crate::schema::Entry;
use crate::schema::Validation;
use crate::schema::v1::EntryV1;
use crate::vocab::Vocabulary;

pub const OLD_CONFIG_FILE: &str = ".config.nuon";
pub const OLD_ENTRY_EXTENSION: &str = "nuon";
const OLD_SCHEMAS: [i64; 2] = [1, 2];
const OLD_TIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.f%:z";

pub struct LegacyInstall {
    pub path: String,
    pub git_hook: bool,
    pub claude_hook: bool,
    pub skill: bool,
    pub justfile: bool,
}

pub struct LegacyConfig {
    pub areas: Vec<String>,
    pub install: Option<LegacyInstall>,
}

fn field<'a>(record: &'a Record, name: &str) -> Option<&'a Value> {
    record
        .get(name)
        .filter(|value| !matches!(value, Value::Nothing { .. }))
}

fn parse_record(text: &str) -> Result<Value, String> {
    nuon::from_nuon(text, None).map_err(|error| error.to_string())
}

fn flag(record: &Record, name: &str) -> bool {
    matches!(record.get(name), Some(Value::Bool { val: true, .. }))
}

pub fn parse_config(text: &str) -> Result<LegacyConfig, String> {
    let value = parse_record(text)?;
    let record = value
        .as_record()
        .map_err(|_| "config is not a record".to_owned())?;
    let areas = field(record, "areas")
        .and_then(|v| v.as_list().ok())
        .filter(|list| !list.is_empty())
        .ok_or_else(|| "areas: must be a non-empty list of strings".to_owned())?;
    let areas = areas
        .iter()
        .map(|v| v.as_str().ok().filter(|s| !s.is_empty()).map(str::to_owned))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| "areas: every area must be a non-empty string".to_owned())?;
    let install = field(record, "install")
        .and_then(|v| v.as_record().ok())
        .map(|r| LegacyInstall {
            path: field(r, "path")
                .and_then(|v| v.as_str().ok())
                .unwrap_or_default()
                .to_owned(),
            git_hook: flag(r, "git_hook"),
            claude_hook: flag(r, "claude_hook"),
            skill: flag(r, "skill"),
            justfile: flag(r, "justfile"),
        });
    Ok(LegacyConfig { areas, install })
}

#[derive(Serialize)]
struct SealedLocation {
    path: serde_json::Value,
    start: serde_json::Value,
    end: serde_json::Value,
}

#[derive(Serialize)]
struct SealedForm {
    schema: serde_json::Value,
    id: serde_json::Value,
    added: serde_json::Value,
    added_at_commit: serde_json::Value,
    area: serde_json::Value,
    priority: serde_json::Value,
    locations: Vec<SealedLocation>,
    note: serde_json::Value,
    blocked_by: serde_json::Value,
}

fn json_of(value: Option<&Value>) -> serde_json::Value {
    match value {
        Some(Value::Int { val, .. }) => serde_json::Value::from(*val),
        Some(Value::String { val, .. }) => serde_json::Value::String(val.clone()),
        Some(Value::Bool { val, .. }) => serde_json::Value::Bool(*val),
        Some(Value::List { vals, .. }) => {
            serde_json::Value::Array(vals.iter().map(|v| json_of(Some(v))).collect())
        }
        _ => serde_json::Value::Null,
    }
}

fn legacy_seal(record: &Record) -> Option<String> {
    let added = match record.get("added") {
        Some(Value::Date { val, .. }) => {
            serde_json::Value::String(val.format(OLD_TIME_FORMAT).to_string())
        }
        _ => return None,
    };
    let locations = match record.get("locations") {
        None | Some(Value::Nothing { .. }) => Vec::new(),
        Some(Value::List { vals, .. }) => {
            let mut out = Vec::with_capacity(vals.len());
            for item in vals {
                let item = item.as_record().ok()?;
                out.push(SealedLocation {
                    path: json_of(item.get("path")),
                    start: json_of(item.get("start")),
                    end: json_of(item.get("end")),
                });
            }
            out
        }
        Some(_) => return None,
    };
    let blocked_by = match record.get("blocked_by") {
        None | Some(Value::Nothing { .. }) => serde_json::Value::Array(Vec::new()),
        other => json_of(other),
    };
    let form = SealedForm {
        schema: json_of(record.get("schema")),
        id: json_of(record.get("id")),
        added,
        added_at_commit: json_of(record.get("added_at_commit")),
        area: json_of(record.get("area")),
        priority: json_of(record.get("priority")),
        locations,
        note: json_of(record.get("note")),
        blocked_by,
    };
    let json = serde_json::to_string(&form).ok()?;
    let digest = Sha256::digest(json.as_bytes());
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn location_of(value: &Value) -> Result<Location, String> {
    let record = value
        .as_record()
        .map_err(|_| "location is not a record".to_owned())?;
    let path = field(record, "path")
        .and_then(|v| v.as_str().ok())
        .ok_or("location path must be a string")?;
    let number = |name: &str| -> Result<Option<u64>, String> {
        match field(record, name) {
            None => Ok(None),
            Some(v) => v
                .as_int()
                .ok()
                .and_then(|n| u64::try_from(n).ok())
                .map(Some)
                .ok_or_else(|| format!("location {name} must be a positive int")),
        }
    };
    Ok(Location {
        path: path.to_owned(),
        start: number("start")?,
        end: number("end")?,
    })
}

pub fn convert_entry(
    stem: &str,
    text: &str,
    vocabulary: Option<&Vocabulary>,
    tags_required: usize,
) -> Result<Entry, Vec<String>> {
    let value = parse_record(text).map_err(|message| vec![message])?;
    let record = value
        .as_record()
        .map_err(|_| vec!["entry is not a record".to_owned()])?;
    let mut problems = Vec::new();
    let schema = record.get("schema").and_then(|v| v.as_int().ok());
    if !schema.is_some_and(|n| OLD_SCHEMAS.contains(&n)) {
        problems.push("schema: unknown schema".to_owned());
    }
    match record.get("seal").and_then(|v| v.as_str().ok()) {
        Some(seal) if legacy_seal(record).as_deref() == Some(seal) => {}
        Some(_) => problems.push("seal: does not match the content".to_owned()),
        None => problems.push("seal: missing".to_owned()),
    }
    let text_field = |name: &str, problems: &mut Vec<String>| {
        field(record, name)
            .and_then(|v| v.as_str().ok())
            .map(str::to_owned)
            .or_else(|| {
                problems.push(format!("{name}: must be a string"));
                None
            })
    };
    let id = text_field("id", &mut problems);
    let commit = text_field("added_at_commit", &mut problems);
    let area = text_field("area", &mut problems);
    let note = text_field("note", &mut problems);
    let priority = field(record, "priority")
        .and_then(|v| v.as_int().ok())
        .or_else(|| {
            problems.push("priority: must be an int".to_owned());
            None
        });
    let added = match record.get("added") {
        Some(Value::Date { val, .. }) => {
            Timestamp::new(val.timestamp(), val.timestamp_subsec_nanos() as i32).ok()
        }
        _ => None,
    };
    if added.is_none() {
        problems.push("added: must be a datetime".to_owned());
    }
    let mut locations = Vec::new();
    match record.get("locations") {
        None | Some(Value::Nothing { .. }) => {}
        Some(Value::List { vals, .. }) => {
            for item in vals {
                match location_of(item) {
                    Ok(location) => locations.push(location),
                    Err(message) => problems.push(message),
                }
            }
        }
        Some(_) => problems.push("locations: must be a list".to_owned()),
    }
    let mut blocked_by = Vec::new();
    match record.get("blocked_by") {
        None | Some(Value::Nothing { .. }) => {}
        Some(Value::List { vals, .. }) => {
            for item in vals {
                match item.as_str() {
                    Ok(text) => blocked_by.push(EntryId::new(text)),
                    Err(_) => problems.push("blocked_by: must be a list of ids".to_owned()),
                }
            }
        }
        Some(_) => problems.push("blocked_by: must be a list of ids".to_owned()),
    }
    let (Some(id), Some(commit), Some(area), Some(note), Some(priority), Some(added)) =
        (id, commit, area, note, priority, added)
    else {
        return Err(problems);
    };
    if !problems.is_empty() {
        return Err(problems);
    }
    let entry = EntryV1 {
        schema: 1,
        id: EntryId::new(id),
        added,
        added_at_commit: CommitSha::new(commit),
        area,
        priority,
        note,
        blocked_by,
        seal: String::new(),
        locations,
    }
    .upgrade()
    .sealed();
    let mut conversion_problems = entry.validate(&Validation {
        vocabulary,
        tags_required,
        ids: None,
        ignore_seal: false,
    });
    if entry.id.as_str() != stem {
        conversion_problems.push(format!(
            "id: {:?} does not match the file name",
            entry.id.as_str()
        ));
    }
    if conversion_problems.is_empty() {
        Ok(entry)
    } else {
        Err(conversion_problems)
    }
}
