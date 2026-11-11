use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Key, Table, Value as TomlValue};

use crate::config::Config;
use crate::dir::CONFIG_FILE;
use crate::entry::Location;
use crate::error::Error;
use crate::lifecycle::{Outcome, retag_entries};
use crate::repo::Repo;
use crate::scope::Scope;
use crate::store::{read_all, write_atomic};
use crate::vocab::normalize_ordered;

pub fn render(config: &Config) -> String {
    let mut lines = Vec::new();
    match &config.tags {
        None => lines.push(
            "tags are free: any name of lowercase letters, digits, `_` and `-` is accepted"
                .to_owned(),
        ),
        Some(vocabulary) => {
            for (name, def) in vocabulary.iter() {
                let policy = def.out_of_scope.unwrap_or(config.out_of_scope);
                let mut line = name.to_owned();
                if !def.description.is_empty() {
                    line.push_str(&format!("  {}", def.description));
                }
                if !def.globs.is_empty() {
                    line.push_str(&format!(
                        "  [globs: {}; out of scope: {}]",
                        def.globs.join(", "),
                        policy.name()
                    ));
                }
                lines.push(line);
            }
        }
    }
    lines.push(format!("tags required per entry: {}", config.tags_required));
    lines.join("\n")
}

pub fn to_json(config: &Config) -> Value {
    let tags: Vec<Value> = config
        .tags
        .iter()
        .flat_map(|v| v.iter())
        .map(|(name, def)| {
            json!({
                "name": name,
                "description": def.description,
                "globs": def.globs,
                "out_of_scope": def.out_of_scope.unwrap_or(config.out_of_scope).name(),
            })
        })
        .collect();
    json!({
        "closed": config.tags.is_some(),
        "tags_required": config.tags_required,
        "out_of_scope": config.out_of_scope.name(),
        "tags": tags,
    })
}

fn join_or_none(tags: &[&str]) -> String {
    if tags.is_empty() {
        "-".to_owned()
    } else {
        tags.join(", ")
    }
}

pub fn render_of(scope: &Scope, locations: &[Location]) -> String {
    let mut lines: Vec<String> = locations
        .iter()
        .map(|l| format!("{}  {}", l.display(), join_or_none(&scope.tags_for(l))))
        .collect();
    let inferred = scope.infer(locations);
    let names: Vec<&str> = inferred.iter().map(String::as_str).collect();
    lines.push(format!("inferred: {}", join_or_none(&names)));
    lines.join("\n")
}

pub fn of_json(scope: &Scope, locations: &[Location]) -> Value {
    let paths: Vec<Value> = locations
        .iter()
        .map(|l| json!({ "path": l.display(), "tags": scope.tags_for(l) }))
        .collect();
    json!({ "paths": paths, "tags": scope.infer(locations) })
}

const KEY_TAGS: &str = "tags";
const KEY_AREAS: &str = "areas";

pub struct Renamed {
    pub old: String,
    pub new: String,
    pub vocabulary: bool,
    pub outcomes: Vec<Outcome>,
}

fn rename_in_array(array: &mut Array, old: &str, new: &str) -> bool {
    let mut found = false;
    for item in array.iter_mut() {
        if item.as_str().is_some_and(|name| name.to_lowercase() == old) {
            let decor = item.decor().clone();
            let mut replacement = TomlValue::from(new);
            *replacement.decor_mut() = decor;
            *item = replacement;
            found = true;
        }
    }
    found
}

fn renamed_key(key: Key, old: &str, new: &str) -> Key {
    if key.get() == old {
        Key::new(new)
            .with_leaf_decor(key.leaf_decor().clone())
            .with_dotted_decor(key.dotted_decor().clone())
    } else {
        key
    }
}

fn rename_in_table(table: &mut Table, old: &str, new: &str) -> bool {
    if !table.contains_key(old) {
        return false;
    }
    let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
    for name in names {
        if let Some((key, item)) = table.remove_entry(&name) {
            table.insert_formatted(&renamed_key(key, old, new), item);
        }
    }
    true
}

fn rename_in_inline_table(table: &mut InlineTable, old: &str, new: &str) -> bool {
    if !table.contains_key(old) {
        return false;
    }
    let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
    for name in names {
        if let Some((key, value)) = table.remove_entry(&name) {
            table.insert_formatted(&renamed_key(key, old, new), value);
        }
    }
    true
}

fn rename_in_item(item: &mut Item, old: &str, new: &str) -> bool {
    match item {
        Item::Table(table) => rename_in_table(table, old, new),
        Item::Value(TomlValue::Array(array)) => rename_in_array(array, old, new),
        Item::Value(TomlValue::InlineTable(table)) => rename_in_inline_table(table, old, new),
        Item::Value(
            TomlValue::String(_)
            | TomlValue::Integer(_)
            | TomlValue::Float(_)
            | TomlValue::Boolean(_)
            | TomlValue::Datetime(_),
        )
        | Item::ArrayOfTables(_)
        | Item::None => false,
    }
}

/// The config text with the tag renamed in place, keeping comments, order and layout; `None` when the vocabulary has no such tag.
pub fn rename_in_config(text: &str, old: &str, new: &str) -> Result<Option<String>, Error> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|source| Error::ConfigRewrite { source })?;
    let mut found = false;
    for key in [KEY_TAGS, KEY_AREAS] {
        if let Some(item) = doc.get_mut(key) {
            found |= rename_in_item(item, old, new);
        }
    }
    Ok(found.then(|| doc.to_string()))
}

fn refusal(message: impl Into<String>) -> Error {
    Error::usage(message)
}

pub async fn rename_tag(repo: &Repo, old: &str, new: &str) -> Result<Renamed, Error> {
    let config = Config::load(&repo.dir).await?;
    let old = old.trim().to_lowercase();
    let new = normalize_ordered(&[new.to_owned()])
        .map_err(|problems| refusal(problems.join("; ")))?
        .into_iter()
        .next()
        .ok_or_else(|| refusal("the new tag name is empty"))?;
    if old == new {
        return Err(refusal(format!("{old} and {new} are the same tag")));
    }
    let listed = |name: &str| {
        config
            .tags
            .as_ref()
            .is_some_and(|vocabulary| vocabulary.contains(name))
    };
    if listed(&new) {
        return Err(refusal(format!("{new} already exists in the vocabulary")));
    }
    let carrying: Vec<String> = read_all(&repo.dir)
        .await?
        .into_iter()
        .filter(|entry| entry.tags.contains(&old))
        .map(|entry| entry.id.to_string())
        .collect();
    let in_vocabulary = listed(&old);
    if !in_vocabulary && carrying.is_empty() {
        return Err(refusal(format!(
            "unknown tag {old}: it is not in the vocabulary and no entry carries it"
        )));
    }
    if in_vocabulary {
        let path = repo.dir.join(CONFIG_FILE);
        let text = tokio::fs::read_to_string(&path)
            .await
            .map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
        let rewritten = rename_in_config(&text, &old, &new)?
            .ok_or_else(|| refusal(format!("cannot find {old} in {path} to rename it there")))?;
        Config::parse(&rewritten, path.as_str())?;
        write_atomic(&path, &rewritten).await?;
    }
    let outcomes = retag_entries(repo, &carrying, &old, &new).await;
    Ok(Renamed {
        old,
        new,
        vocabulary: in_vocabulary,
        outcomes,
    })
}
