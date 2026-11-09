use serde_json::{Value, json};

use crate::config::Config;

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
