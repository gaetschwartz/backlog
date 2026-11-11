use toml_edit::{DocumentMut, Item, Key, Value};

use crate::config::CONFIG_SCHEMA;
use crate::version::Version;

const AREAS_TAGS_REQUIRED: i64 = 1;

pub struct Upgrade {
    pub text: String,
    pub from: u32,
    pub changes: Vec<String>,
}

type Step = fn(&mut DocumentMut) -> Result<Vec<String>, String>;

const STEPS: [Step; 1] = [v1_to_v2];
const _: () = assert!(STEPS.len() + 1 == CONFIG_SCHEMA as usize);

fn v1_to_v2(doc: &mut DocumentMut) -> Result<Vec<String>, String> {
    let mut changes = Vec::new();
    let table = doc.as_table_mut();
    if let Some((key, mut item)) = table.remove_entry("areas") {
        if let Item::Value(Value::Array(names)) = &mut item {
            for name in names.iter_mut() {
                let lower = name.as_str().map(str::to_lowercase);
                if let Some(lower) = lower.filter(|l| name.as_str() != Some(l)) {
                    let decor = name.decor().clone();
                    *name = Value::from(lower);
                    *name.decor_mut() = decor;
                }
            }
        }
        let mut renamed = Key::new("tags");
        *renamed.leaf_decor_mut() = key.leaf_decor().clone();
        table.insert_formatted(&renamed, item);
        changes.push("areas -> tags".to_owned());
        if !table.contains_key("tags_required") {
            table.insert("tags_required", toml_edit::value(AREAS_TAGS_REQUIRED));
            changes.push(format!("tags_required = {AREAS_TAGS_REQUIRED}"));
        }
    }
    Ok(changes)
}

fn read_schema(doc: &DocumentMut) -> Result<u32, String> {
    match doc.get("schema") {
        None => Ok(1),
        Some(item) => item
            .as_integer()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| "schema: must be a positive integer".to_owned()),
    }
}

fn set_schema(doc: &mut DocumentMut, schema: u32) {
    let new = Value::from(i64::from(schema));
    let table = doc.as_table_mut();
    if let Some(Item::Value(old)) = table.get_mut("schema") {
        let decor = old.decor().clone();
        *old = new;
        *old.decor_mut() = decor;
        return;
    }
    let mut taken = Vec::new();
    let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
    for name in names {
        if let Some(pair) = table.remove_entry(&name) {
            taken.push(pair);
        }
    }
    let mut key = Key::new("schema");
    if let Some((first, _)) = taken.first_mut()
        && let Some(prefix) = first.leaf_decor().prefix().cloned()
    {
        key.leaf_decor_mut().set_prefix(prefix);
        first.leaf_decor_mut().set_prefix("");
    }
    table.insert_formatted(&key, Item::Value(new));
    for (key, item) in taken {
        table.insert_formatted(&key, item);
    }
}

fn bump_min_version(doc: &mut DocumentMut, current: Version) -> bool {
    let table = doc.as_table_mut();
    let behind = match table.get("min_version").and_then(Item::as_str) {
        Some(text) => Version::parse(text).is_none_or(|v| v < current),
        None => true,
    };
    if !behind {
        return false;
    }
    let new = Value::from(current.to_string());
    if let Some(Item::Value(old)) = table.get_mut("min_version") {
        let decor = old.decor().clone();
        *old = new;
        *old.decor_mut() = decor;
    } else {
        table.insert("min_version", Item::Value(new));
    }
    true
}

pub fn upgrade(text: &str, force_bump: bool, current: Version) -> Result<Option<Upgrade>, String> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let from = read_schema(&doc)?;
    if from == 0 || from > CONFIG_SCHEMA {
        return Err(format!(
            "schema: {from} is not supported by this backlog (latest {CONFIG_SCHEMA}); run `backlog self update`"
        ));
    }
    let mut changes = Vec::new();
    for step in &STEPS[(from as usize - 1)..] {
        changes.extend(step(&mut doc)?);
    }
    if let Some(Item::Table(install)) = doc.get_mut("install")
        && install.remove("justfile").is_some()
    {
        changes.push("drop install.justfile".to_owned());
    }
    if from < CONFIG_SCHEMA {
        set_schema(&mut doc, CONFIG_SCHEMA);
        changes.push(format!("schema = {CONFIG_SCHEMA}"));
    }
    if (from < CONFIG_SCHEMA || force_bump) && bump_min_version(&mut doc, current) {
        changes.push(format!("min_version = {current}"));
    }
    if changes.is_empty() {
        return Ok(None);
    }
    Ok(Some(Upgrade {
        text: doc.to_string(),
        from,
        changes,
    }))
}
