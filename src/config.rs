use camino::Utf8Path;
use serde::{Deserialize, Serialize};

use crate::dir::CONFIG_FILE;
use crate::entry::EntryId;
use crate::error::Error;
use crate::schema::Validation;
use crate::version::Version;
use crate::vocab::{OutOfScope, Vocabulary};

pub const CONFIG_SCHEMA: u32 = 2;
const AREAS_TAGS_REQUIRED: usize = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    #[serde(default)]
    pub git_hook: bool,
    #[serde(default)]
    pub claude_hook: bool,
    #[serde(default)]
    pub skill: bool,
    /// Obsolete key, read so older configs parse; `backlog migrate` drops it.
    #[serde(default, rename = "justfile", skip_serializing)]
    pub obsolete_justfile: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Config {
    pub schema: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub tags_required: usize,
    #[serde(skip_serializing_if = "is_default_policy")]
    pub out_of_scope: OutOfScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<Install>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vocabulary>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    schema: Option<u32>,
    areas: Option<Vec<String>>,
    tags: Option<Vocabulary>,
    tags_required: Option<usize>,
    out_of_scope: Option<OutOfScope>,
    min_version: Option<String>,
    install: Option<Install>,
}

fn check_min_version(table: &toml::Table) -> Result<(), Error> {
    let required = table
        .get("min_version")
        .and_then(toml::Value::as_str)
        .and_then(Version::parse);
    let current = Version::current();
    match required {
        Some(required) if current < required => Err(Error::TooOld {
            required: required.to_string(),
            current: current.to_string(),
        }),
        Some(_) | None => Ok(()),
    }
}

const fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_default_policy(policy: &OutOfScope) -> bool {
    *policy == OutOfScope::default()
}

impl Config {
    pub fn new(tags: Option<Vocabulary>, tags_required: usize, min_version: Version) -> Self {
        Self {
            schema: CONFIG_SCHEMA,
            min_version: Some(min_version.to_string()),
            tags_required,
            out_of_scope: OutOfScope::default(),
            install: None,
            tags,
        }
    }

    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.schema == 0 || self.schema > CONFIG_SCHEMA {
            problems.push(format!(
                "schema: {} is not supported by this backlog (latest {CONFIG_SCHEMA}); run `backlog self update`",
                self.schema
            ));
        }
        if let Some(tags) = &self.tags {
            if tags.is_empty() {
                problems.push(
                    "tags: a closed set needs at least one tag; omit the key for free tags"
                        .to_owned(),
                );
            }
            problems.extend(tags.problems());
            if self.tags_required > tags.len() {
                problems.push("tags_required: more than the closed set has tags".to_owned());
            }
        }
        if let Some(text) = &self.min_version
            && Version::parse(text).is_none()
        {
            problems.push(format!("min_version: not a version: {text}"));
        }
        problems
    }

    /// Structural validation: tag membership in the closed set is not checked.
    pub fn validation<'a>(
        &'a self,
        ids: Option<&'a [EntryId]>,
        ignore_seal: bool,
    ) -> Validation<'a> {
        Validation {
            vocabulary: None,
            tags_required: self.tags_required,
            ids,
            ignore_seal,
        }
    }

    /// Structural validation that also holds every tag to the closed set.
    pub fn strict_validation<'a>(
        &'a self,
        ids: Option<&'a [EntryId]>,
        ignore_seal: bool,
    ) -> Validation<'a> {
        Validation {
            vocabulary: self.tags.as_ref(),
            tags_required: self.tags_required,
            ids,
            ignore_seal,
        }
    }

    pub fn is_outdated(&self) -> bool {
        self.schema < CONFIG_SCHEMA
    }

    pub fn required_version(&self) -> Option<Version> {
        self.min_version.as_deref().and_then(Version::parse)
    }

    pub fn render(&self) -> Result<String, Error> {
        toml::to_string_pretty(self).map_err(|source| Error::ConfigWrite { source })
    }

    pub fn parse(text: &str, label: &str) -> Result<Self, Error> {
        let parse_error = |source| Error::ConfigParse {
            label: label.to_owned(),
            source,
        };
        let table: toml::Table = text.parse().map_err(parse_error)?;
        check_min_version(&table)?;
        let raw: RawConfig = toml::from_str(text).map_err(parse_error)?;
        let mut problems = Vec::new();
        let (schema, tags, tags_required) = match raw.areas {
            Some(areas) => {
                if raw.tags.is_some() {
                    problems.push("areas: cannot be combined with tags".to_owned());
                }
                if raw.schema.is_some_and(|s| s >= 2) {
                    problems.push("areas: only valid on schema 1; use tags".to_owned());
                }
                let names = areas.into_iter().map(|area| area.to_lowercase());
                (
                    1,
                    Some(Vocabulary::from_names(names)),
                    raw.tags_required.unwrap_or(AREAS_TAGS_REQUIRED),
                )
            }
            None => (
                raw.schema.unwrap_or(1),
                raw.tags,
                raw.tags_required.unwrap_or(0),
            ),
        };
        let config = Self {
            schema,
            min_version: raw.min_version,
            tags_required,
            out_of_scope: raw.out_of_scope.unwrap_or_default(),
            install: raw.install,
            tags,
        };
        problems.extend(config.problems());
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(Error::ConfigInvalid {
                label: label.to_owned(),
                problems,
            })
        }
    }

    /// Refuses when the config of `dir` asks for a newer binary; a missing or unparsable config is left to the command to report.
    pub async fn enforce_min_version(dir: &Utf8Path) -> Result<(), Error> {
        let path = dir.join(CONFIG_FILE);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => return Err(Error::Io { path, source }),
        };
        match text.parse::<toml::Table>() {
            Ok(table) => check_min_version(&table),
            Err(_) => Ok(()),
        }
    }

    pub async fn load(dir: &Utf8Path) -> Result<Self, Error> {
        if !dir.exists() {
            return Err(Error::MissingDirectory {
                dir: dir.to_owned(),
            });
        }
        let path = dir.join(CONFIG_FILE);
        if !path.exists() {
            return Err(Error::MissingConfig { path });
        }
        let text = tokio::fs::read_to_string(&path)
            .await
            .map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
        Self::parse(&text, path.as_str())
    }
}
