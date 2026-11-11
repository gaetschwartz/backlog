use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};

use crate::config::Config;
use crate::entry::Location;
use crate::vocab::OutOfScope;

fn build_glob(pattern: &str) -> Result<Glob, globset::Error> {
    GlobBuilder::new(pattern).literal_separator(true).build()
}

fn location_matches(set: &GlobSet, location: &Location) -> bool {
    let stored = crate::pathspec::lexical(&location.path);
    let path = stored.trim_end_matches('/');
    set.is_match(path) || (location.start.is_none() && set.is_match(format!("{path}/")))
}

pub struct PathMatcher(GlobSet);

impl PathMatcher {
    pub fn new(patterns: &[String]) -> Result<Self, String> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            let glob = build_glob(pattern).map_err(|error| format!("{pattern:?}: {error}"))?;
            builder.add(glob);
        }
        builder.build().map(Self).map_err(|error| error.to_string())
    }

    pub fn matches(&self, location: &Location) -> bool {
        location_matches(&self.0, location)
    }

    pub fn matches_any(&self, locations: &[Location]) -> bool {
        locations.iter().any(|l| self.matches(l))
    }
}

struct ScopedTag {
    name: String,
    globs: Vec<String>,
    matcher: PathMatcher,
    policy: OutOfScope,
}

pub struct Violation {
    pub tag: String,
    pub globs: Vec<String>,
    pub policy: OutOfScope,
    pub locations: Vec<String>,
}

impl Violation {
    pub fn message(&self) -> String {
        format!(
            "tag {:?} is out of scope: none of the locations ({}) match its globs ({})",
            self.tag,
            self.locations.join(", "),
            self.globs.join(", ")
        )
    }
}

#[derive(Default)]
pub struct Scope {
    tags: Vec<ScopedTag>,
}

impl Scope {
    pub fn new(config: &Config) -> Self {
        let tags = config
            .tags
            .iter()
            .flat_map(|vocabulary| vocabulary.iter())
            .filter(|(_, def)| !def.globs.is_empty())
            .filter_map(|(name, def)| {
                Some(ScopedTag {
                    name: name.to_owned(),
                    globs: def.globs.clone(),
                    matcher: PathMatcher::new(&def.globs).ok()?,
                    policy: def.out_of_scope.unwrap_or(config.out_of_scope),
                })
            })
            .collect();
        Self { tags }
    }

    pub fn tags_for(&self, location: &Location) -> Vec<&str> {
        self.tags
            .iter()
            .filter(|tag| tag.matcher.matches(location))
            .map(|tag| tag.name.as_str())
            .collect()
    }

    pub fn infer(&self, locations: &[Location]) -> Vec<String> {
        self.tags
            .iter()
            .filter(|tag| tag.matcher.matches_any(locations))
            .map(|tag| tag.name.clone())
            .collect()
    }

    pub fn violations(&self, tags: &[String], locations: &[Location]) -> Vec<Violation> {
        self.tags
            .iter()
            .filter(|scoped| tags.contains(&scoped.name))
            .filter(|scoped| !scoped.matcher.matches_any(locations))
            .map(|scoped| Violation {
                tag: scoped.name.clone(),
                globs: scoped.globs.clone(),
                policy: scoped.policy,
                locations: locations.iter().map(Location::display).collect(),
            })
            .collect()
    }
}
