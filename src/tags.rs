use serde_json::{Value, json};

use crate::config::Config;
use crate::entry::Location;
use crate::scope::Scope;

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
