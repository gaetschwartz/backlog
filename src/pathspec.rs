use camino::{Utf8Path, Utf8PathBuf};

use crate::dir;
use crate::entry::Location;
use crate::error::Error;
use crate::git::Git;

const BACKSLASH: char = '\\';
const NOT_FOUND_HINT: &str =
    "paths are relative to the repository root, or to the current directory";

const UNCOMMITTED_FILE: &str = "is not committed yet; commit it first (a defect in code you are writing now is fixed, not recorded)";

/// Rewrites a path to its stored shape: forward slashes, no `.` segments, `..` folded in.
pub fn lexical(path: &str) -> String {
    let slashed = path.replace(BACKSLASH, "/");
    let trailing = slashed.ends_with('/') && slashed.len() > 1;
    let normalized = dir::lexical_normalize(Utf8Path::new(&slashed));
    let text = normalized.as_str().replace(BACKSLASH, "/");
    if trailing && !text.is_empty() {
        format!("{text}/")
    } else {
        text
    }
}

fn is_rooted(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || matches!(bytes, [letter, b':', b'/', ..] if letter.is_ascii_alphabetic())
}

fn same_prefix(path: &str, root: &str) -> bool {
    if cfg!(windows) {
        path.eq_ignore_ascii_case(root)
    } else {
        path == root
    }
}

fn strip_root(roots: &[String], path: &str) -> Option<String> {
    roots.iter().find_map(|root| {
        let head = path.get(..root.len())?;
        let rest = path.get(root.len()..)?;
        if !same_prefix(head, root) {
            return None;
        }
        if rest.is_empty() {
            return Some(String::new());
        }
        rest.strip_prefix('/').map(str::to_owned)
    })
}

/// Strips the root from an absolute path that reaches the repository through a symlink.
fn strip_linked_root(roots: &[String], path: &str) -> Option<String> {
    let ancestors: Vec<&Utf8Path> = Utf8Path::new(path).ancestors().collect();
    ancestors.into_iter().rev().find_map(|ancestor| {
        let canonical = lexical(dir::canonicalize(ancestor).ok()?.as_str());
        if !roots.iter().any(|root| same_prefix(&canonical, root)) {
            return None;
        }
        let rest = path.get(ancestor.as_str().len()..)?;
        Some(rest.trim_start_matches('/').to_owned())
    })
}

fn relative_to_root(roots: &[String], path: &str) -> Option<String> {
    strip_root(roots, path).or_else(|| strip_linked_root(roots, path))
}

fn unrooted(roots: &[String], text: &str) -> Option<String> {
    let slashed = lexical(text);
    if is_rooted(&slashed) {
        relative_to_root(roots, &slashed)
    } else {
        Some(slashed)
    }
}

/// The repository root and the current directory, for turning what a user typed into repository-relative paths.
#[derive(Clone, Debug, Default)]
pub struct PathBase {
    roots: Vec<String>,
    cwd_rel: Option<String>,
}

/// A location resolved against HEAD.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub locations: Vec<Location>,
    pub rewritten: Vec<Location>,
}

impl PathBase {
    pub fn new(root: Option<&Utf8Path>, cwd: &Utf8Path) -> Self {
        let Some(root) = root else {
            return Self::default();
        };
        let mut roots = vec![lexical(root.as_str())];
        let canonical_root = dir::canonicalize(root).ok();
        if let Some(canonical) = &canonical_root {
            let text = lexical(canonical.as_str());
            if !roots.contains(&text) {
                roots.push(text);
            }
        }
        let mut cwds: Vec<Utf8PathBuf> = vec![cwd.to_owned()];
        cwds.extend(dir::canonicalize(cwd).ok());
        let cwd_rel = cwds
            .iter()
            .find_map(|candidate| strip_root(&roots, &lexical(candidate.as_str())));
        Self { roots, cwd_rel }
    }

    /// The forms a `--path` substring or `--glob` pattern can take, repository-relative first and current-directory-relative second; a filter matches when any form does.
    pub fn query(&self, text: &str) -> Vec<String> {
        let found = self.candidates(text);
        if found.is_empty() {
            vec![unrooted(&self.roots, text).unwrap_or_else(|| text.replace(BACKSLASH, "/"))]
        } else {
            found
        }
    }

    /// The first form of `path` that exists at HEAD, else the repository-relative form.
    pub async fn existing_or_first(&self, git: &Git, path: &str) -> Result<String, Error> {
        let forms = self.query(path);
        for form in &forms {
            if git.object_type(&format!("HEAD:{form}")).await?.is_some() {
                return Ok(form.clone());
            }
        }
        Ok(forms.into_iter().next().unwrap_or_else(|| lexical(path)))
    }

    fn candidates(&self, path: &str) -> Vec<String> {
        let slashed = path.replace(BACKSLASH, "/");
        if is_rooted(&slashed) {
            return relative_to_root(&self.roots, &lexical(&slashed))
                .into_iter()
                .collect();
        }
        let direct = lexical(&slashed);
        let from_cwd = self
            .cwd_rel
            .as_deref()
            .filter(|rel| !rel.is_empty())
            .map(|rel| lexical(&format!("{rel}/{slashed}")));
        let mut found: Vec<String> = Vec::new();
        for candidate in std::iter::once(direct).chain(from_cwd) {
            let escapes = candidate == ".." || candidate.starts_with("../");
            if !escapes && !candidate.is_empty() && !found.contains(&candidate) {
                found.push(candidate);
            }
        }
        found
    }

    async fn resolve_path(&self, git: &Git, path: &str) -> Result<Result<String, String>, Error> {
        let candidates = self.candidates(path);
        for candidate in &candidates {
            if git
                .object_type(&format!("HEAD:{candidate}"))
                .await?
                .is_some()
            {
                return Ok(Ok(candidate.clone()));
            }
        }
        if uncommitted_path(git, &candidates).await? {
            return Ok(Err(format!("{path} {UNCOMMITTED_FILE}")));
        }
        let mut message = format!("{path}: not found at HEAD ({NOT_FOUND_HINT})");
        if let Some(near) = case_variant(git, &candidates).await? {
            message.push_str(&format!("; did you mean {near}?"));
        }
        Ok(Err(message))
    }

    /// Resolves location specs against HEAD, collecting every problem rather than stopping at the first.
    pub async fn resolve(
        &self,
        git: &Git,
        specs: &[String],
    ) -> Result<Result<Resolved, Vec<String>>, Error> {
        let mut locations = Vec::with_capacity(specs.len());
        let mut rewritten = Vec::new();
        let mut problems = Vec::new();
        for spec in specs {
            let parsed = Location::parse(spec);
            if parsed.start == Some(0) {
                problems.push(format!("{}: line numbers start at 1", parsed.display()));
                continue;
            }
            match self.resolve_path(git, &parsed.path).await? {
                Ok(stored) => {
                    let location = Location {
                        path: stored,
                        start: parsed.start,
                        end: parsed.end,
                    };
                    if location.path != parsed.path {
                        rewritten.push(location.clone());
                    }
                    locations.push(location);
                }
                Err(message) => problems.push(message),
            }
        }
        if problems.is_empty() {
            Ok(Ok(Resolved {
                locations,
                rewritten,
            }))
        } else {
            Ok(Err(problems))
        }
    }
}

async fn uncommitted_path(git: &Git, candidates: &[String]) -> Result<bool, Error> {
    if candidates.is_empty() {
        return Ok(false);
    }
    let listing = git
        .out(&[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .await?;
    Ok(listing.split('\0').any(|known| {
        candidates
            .iter()
            .any(|candidate| known == candidate.trim_end_matches('/'))
    }))
}

async fn case_variant(git: &Git, candidates: &[String]) -> Result<Option<String>, Error> {
    if candidates.is_empty() {
        return Ok(None);
    }
    let listing = git
        .out(&["ls-tree", "-r", "--name-only", "-z", "HEAD"])
        .await?;
    let found = listing.split('\0').find(|tracked| {
        candidates
            .iter()
            .any(|candidate| tracked.eq_ignore_ascii_case(candidate.trim_end_matches('/')))
    });
    Ok(found.map(str::to_owned))
}
