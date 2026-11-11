use std::fmt;

use globset::GlobBuilder;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutOfScope {
    Allow,
    #[default]
    Warn,
    Deny,
}

impl OutOfScope {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Warn => "warn",
            Self::Deny => "deny",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagDef {
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub globs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_scope: Option<OutOfScope>,
}

impl TagDef {
    fn is_bare(&self) -> bool {
        *self == Self::default()
    }

    fn only_description(&self) -> bool {
        self.globs.is_empty() && self.out_of_scope.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Vocabulary(Vec<(String, TagDef)>);

pub fn tag_problem(name: &str) -> Option<String> {
    let mut chars = name.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest_ok =
        chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if first_ok && rest_ok {
        None
    } else {
        Some(format!(
            "invalid tag {name:?}: use lowercase letters, digits, `_` and `-`, starting with a letter or digit"
        ))
    }
}

pub fn normalize_ordered(items: &[String]) -> Result<Vec<String>, Vec<String>> {
    let mut tags: Vec<String> = Vec::new();
    let mut problems = Vec::new();
    for item in items {
        let tag = item.trim().to_lowercase();
        if let Some(problem) = tag_problem(&tag) {
            problems.push(problem);
        } else if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    if problems.is_empty() {
        Ok(tags)
    } else {
        Err(problems)
    }
}

pub fn normalize_tags(items: &[String]) -> Result<Vec<String>, Vec<String>> {
    let mut tags = normalize_ordered(items)?;
    tags.sort();
    Ok(tags)
}

impl Vocabulary {
    pub fn from_names(names: impl IntoIterator<Item = String>) -> Self {
        Self(
            names
                .into_iter()
                .map(|name| (name, TagDef::default()))
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &TagDef)> {
        self.0.iter().map(|(name, def)| (name.as_str(), def))
    }

    pub fn get(&self, name: &str) -> Option<&TagDef> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, def)| def)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.iter().map(|(name, _)| name.as_str()).collect()
    }

    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (index, (name, def)) in self.0.iter().enumerate() {
            if name.is_empty() {
                problems.push("tags: every tag must be a non-empty string".to_owned());
            } else if let Some(problem) = tag_problem(name) {
                problems.push(format!("tags: {problem}"));
            }
            if self.0[..index].iter().any(|(other, _)| other == name) {
                problems.push(format!("tags: duplicate tag {name:?}"));
            }
            for glob in &def.globs {
                if let Err(error) = GlobBuilder::new(glob).literal_separator(true).build() {
                    problems.push(format!("tags.{name}.globs: {glob:?}: {error}"));
                }
            }
        }
        problems
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TagValue {
    Description(String),
    Def(TagDef),
}

struct VocabularyVisitor;

impl<'de> Visitor<'de> for VocabularyVisitor {
    type Value = Vocabulary;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of tag names or a table of tag definitions")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vocabulary, A::Error> {
        let mut tags = Vec::new();
        while let Some(name) = seq.next_element::<String>()? {
            tags.push((name, TagDef::default()));
        }
        Ok(Vocabulary(tags))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vocabulary, A::Error> {
        let mut tags = Vec::new();
        while let Some((name, value)) = map.next_entry::<String, TagValue>()? {
            let def = match value {
                TagValue::Description(description) => TagDef {
                    description,
                    ..TagDef::default()
                },
                TagValue::Def(def) => def,
            };
            tags.push((name, def));
        }
        Ok(Vocabulary(tags))
    }
}

impl<'de> Deserialize<'de> for Vocabulary {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(VocabularyVisitor)
            .map_err(de::Error::custom)
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum TagValueRef<'a> {
    Description(&'a str),
    Def(&'a TagDef),
}

impl Serialize for Vocabulary {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.iter().all(|(_, def)| def.is_bare()) {
            let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
            for (name, _) in &self.0 {
                seq.serialize_element(name)?;
            }
            return seq.end();
        }
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, def) in &self.0 {
            let value = if def.only_description() {
                TagValueRef::Description(&def.description)
            } else {
                TagValueRef::Def(def)
            };
            map.serialize_entry(name, &value)?;
        }
        map.end()
    }
}

pub fn unlisted_problem(tag: &str) -> String {
    format!("{tag} is not in the configured tags")
}

/// Tags of `tags` that a closed `vocabulary` does not list; a free vocabulary lists everything.
pub fn unlisted_tags<'a>(vocabulary: Option<&Vocabulary>, tags: &'a [String]) -> Vec<&'a str> {
    let Some(vocabulary) = vocabulary else {
        return Vec::new();
    };
    tags.iter()
        .map(String::as_str)
        .filter(|tag| !vocabulary.contains(tag))
        .collect()
}

/// Membership errors for the tags being added to an entry.
pub fn added_tag_problems(
    vocabulary: Option<&Vocabulary>,
    tags: &[String],
    already: &[String],
) -> Vec<String> {
    let added: Vec<String> = tags
        .iter()
        .filter(|tag| !already.contains(tag))
        .cloned()
        .collect();
    unlisted_tags(vocabulary, &added)
        .into_iter()
        .map(|tag| format!("tags: {}", unlisted_problem(tag)))
        .collect()
}
