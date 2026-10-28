use camino::Utf8Path;
use serde::{Deserialize, Serialize};

use crate::dir::CONFIG_FILE;
use crate::error::Error;
use crate::version::Version;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    #[serde(default)]
    pub git_hook: bool,
    #[serde(default)]
    pub claude_hook: bool,
    #[serde(default)]
    pub skill: bool,
    #[serde(default)]
    pub justfile: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub areas: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<Install>,
}

impl Config {
    pub fn new(areas: Vec<String>, min_version: Version) -> Self {
        Self {
            areas,
            min_version: Some(min_version.to_string()),
            install: None,
        }
    }

    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.areas.is_empty() {
            problems.push("areas: must be a non-empty list of strings".to_owned());
        }
        if self.areas.iter().any(String::is_empty) {
            problems.push("areas: every area must be a non-empty string".to_owned());
        }
        let mut sorted: Vec<&String> = self.areas.iter().collect();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != self.areas.len() {
            problems.push("areas: duplicates".to_owned());
        }
        if let Some(text) = &self.min_version {
            if Version::parse(text).is_none() {
                problems.push(format!("min_version: not a version: {text}"));
            }
        }
        problems
    }

    pub fn required_version(&self) -> Option<Version> {
        self.min_version.as_deref().and_then(Version::parse)
    }

    pub fn render(&self) -> Result<String, Error> {
        toml::to_string_pretty(self).map_err(|source| Error::ConfigWrite { source })
    }

    pub fn parse(text: &str, label: &str) -> Result<Self, Error> {
        let table: toml::Table = text.parse().map_err(|source| Error::ConfigParse {
            label: label.to_owned(),
            source,
        })?;
        if let Some(required) = table
            .get("min_version")
            .and_then(toml::Value::as_str)
            .and_then(Version::parse)
        {
            let current = Version::current();
            if current < required {
                return Err(Error::TooOld {
                    required: required.to_string(),
                    current: current.to_string(),
                });
            }
        }
        let config: Self = table.try_into().map_err(|source| Error::ConfigParse {
            label: label.to_owned(),
            source,
        })?;
        let problems = config.problems();
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(Error::ConfigInvalid {
                label: label.to_owned(),
                problems,
            })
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
