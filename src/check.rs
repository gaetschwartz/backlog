use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use camino::Utf8Path;
use serde::{Deserialize, Serialize};

use crate::conc::{GIT_CONCURRENCY, map_concurrent};
use crate::config::Config;
use crate::conflict;
use crate::deps::find_cycles;
use crate::dir::{CONFIG_FILE, ENTRY_EXTENSION};
use crate::entry::{EntryId, IdSet, entry_ref, id_ref};
use crate::error::{Error, MIGRATE_HINT};
use crate::git::PinRef;
use crate::init::Feature;
use crate::init::git_hook;
use crate::init::refresh::{self, FileStatus};
use crate::pin_context::PinContext;
use crate::refs::{
    PinStanding, RemoteStanding, has_remote_branches, legacy_refs, pinned_ids, pins_held_elsewhere,
};
use crate::repo::Repo;
use crate::resolve::resolve_location;
use crate::schema::{Entry, LATEST};
use crate::scope::Scope;
use crate::store::{FileEntry, is_entry_name, read_files, stem_of, stray_files, symlinked_files};
use crate::vocab::{OutOfScope, unlisted_tags};

const SYMLINK_MODE: &str = "120000";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Finding {
    pub level: Level,
    #[serde(rename = "where")]
    pub place: String,
    pub message: String,
}

impl Finding {
    pub fn new(level: Level, place: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            level,
            place: place.into(),
            message: message.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckDepth {
    Full,
    ErrorsOnly,
}

pub struct EntryContext<'a> {
    pub config: &'a Config,
    pub scope: &'a Scope,
    pub ids: &'a IdSet,
    pub ignore_seal: bool,
}

pub async fn entry_findings(
    repo: &Repo,
    entry: &Entry,
    stem: &str,
    context: &EntryContext<'_>,
    depth: CheckDepth,
) -> Result<Vec<(Level, String)>, Error> {
    let options = context
        .config
        .validation(Some(context.ids), context.ignore_seal);
    let problems = entry.validate(&options);
    let mut findings: Vec<(Level, String)> =
        problems.iter().map(|m| (Level::Error, m.clone())).collect();
    if entry.id.as_str() != stem {
        findings.push((
            Level::Error,
            format!("id: {:?} does not match the file name", entry.id.as_str()),
        ));
    }
    if !problems.is_empty() {
        return Ok(findings);
    }
    match depth {
        CheckDepth::Full => {
            for violation in context.scope.violations(&entry.tags, &entry.locations) {
                if violation.policy != OutOfScope::Allow {
                    findings.push((Level::Warning, violation.message()));
                }
            }
        }
        CheckDepth::ErrorsOnly => {}
    }
    let commit = &entry.added_at_commit;
    if repo.git.commit_exists(commit.as_str()).await? {
        for location in &entry.locations {
            for message in
                resolve_location(&repo.git, commit.as_str(), commit.short(), location).await?
            {
                findings.push((Level::Error, format!("location: {message}")));
            }
        }
    }
    Ok(findings)
}

fn retired_tag_findings(config: &Config, entries: &[Entry]) -> Vec<Finding> {
    let mut carrying: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in entries {
        for tag in unlisted_tags(config.tags.as_ref(), &entry.tags) {
            carrying.entry(tag).or_default().push(entry.id.as_str());
        }
    }
    carrying
        .into_iter()
        .map(|(tag, mut ids)| {
            ids.sort_unstable();
            Finding::new(
                Level::Warning,
                CONFIG_FILE,
                format!(
                    "tag {tag:?} is no longer in the configured tags ({}: {}); restore it in {CONFIG_FILE} or run backlog tags rename {tag} <new>",
                    crate::plural::entries(ids.len()),
                    ids.join(", ")
                ),
            )
        })
        .collect()
}

fn count_entries(ids: &[&str], singular: &str, plural: &str) -> String {
    let (noun, rest) = if ids.len() == 1 {
        ("entry", singular)
    } else {
        ("entries", plural)
    };
    format!("{} {noun} {rest}", ids.len())
}

fn pin_ref_findings(refs: &[PinRef]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for pin in refs {
        let Some(commit) = &pin.commit else {
            continue;
        };
        if pin.sha != *commit {
            let name = entry_ref(&pin.id, commit);
            findings.push(Finding::new(
                Level::Error,
                name.clone(),
                format!(
                    "pin ref {name} points to {}, not to the commit it names; backlog repair-refs fixes it",
                    pin.sha
                ),
            ));
        }
    }
    findings
}

async fn pin_standing_findings(
    repo: &Repo,
    entries: &[Entry],
    refs: &[PinRef],
) -> Result<Vec<Finding>, Error> {
    let mut findings = Vec::new();
    let remotes = has_remote_branches(repo).await?;
    let named_pins: HashSet<(&str, &str)> = refs
        .iter()
        .filter_map(|r| Some((r.id.as_str(), r.commit.as_deref()?)))
        .collect();
    let standings = RemoteStanding::classify(
        repo,
        entries
            .iter()
            .filter(|entry| {
                entry.resolution.is_none()
                    && !entry.locations.is_empty()
                    && entry.added_at_commit.is_full()
            })
            .map(|entry| entry.added_at_commit.as_str()),
        remotes,
    )
    .await?;
    let mut unpinned: Vec<&str> = Vec::new();
    let mut missing: Vec<&str> = Vec::new();
    let mut off_remote: Vec<&str> = Vec::new();
    let pins = PinContext::new(repo);
    for entry in entries {
        let commit = &entry.added_at_commit;
        if entry.locations.is_empty() || !commit.is_full() {
            continue;
        }
        let id = entry.id.as_str();
        let named = named_pins.contains(&(id, commit.as_str()));
        let resolved = entry.resolution.is_some();
        if named && resolved {
            continue;
        }
        let standing = standings
            .of(repo, commit.as_str(), remotes && !resolved)
            .await?;
        if !named && standing != PinStanding::MissingCommit {
            unpinned.push(id);
        }
        if resolved {
            continue;
        }
        match standing {
            PinStanding::MissingCommit => missing.push(id),
            PinStanding::OffRemote => {
                if !pins.choose(&entry.locations).await?.off_remote {
                    off_remote.push(id);
                }
            }
            PinStanding::Settled => {}
        }
    }
    if !unpinned.is_empty() {
        findings.push(Finding::new(
            Level::Warning,
            "pin refs",
            format!(
                "{} (normal in a fresh clone or CI); backlog repair-refs recreates them: {}",
                count_entries(&unpinned, "has no local pin ref", "have no local pin ref"),
                unpinned.join(", ")
            ),
        ));
    }
    if !missing.is_empty() {
        findings.push(Finding::new(
            Level::Warning,
            "pins",
            format!(
                "{}; fix each with backlog edit <id> <locations> after checking the lines at HEAD; backlog repin prints the command: {}",
                count_entries(
                    &missing,
                    "pins a commit that is not in this clone",
                    "pin commits that are not in this clone"
                ),
                missing.join(", ")
            ),
        ));
    }
    if !off_remote.is_empty() {
        findings.push(Finding::new(
            Level::Warning,
            "pins",
            format!(
                "{}; run backlog repin: {}",
                count_entries(
                    &off_remote,
                    "is pinned to a commit that is on no remote branch",
                    "are pinned to commits that are on no remote branch"
                ),
                off_remote.join(", ")
            ),
        ));
    }
    Ok(findings)
}

fn base_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn is_child_data_file(rel: &str, path: &str) -> bool {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    parent == rel && name.ends_with(&format!(".{ENTRY_EXTENSION}")) && name != CONFIG_FILE
}

fn is_child_entry(rel: &str, path: &str) -> bool {
    is_child_data_file(rel, path) && is_entry_name(base_name(path))
}

struct Sources {
    config: Config,
    files: Vec<FileEntry>,
    strays: Vec<String>,
    symlinks: Vec<String>,
    deleted: HashSet<String>,
}

async fn staged_sources(repo: &Repo) -> Result<Sources, Error> {
    let rel = repo.rel.as_str();
    let staged = repo.git.index_records(repo.scope()).await?;
    let strays = staged
        .iter()
        .filter(|r| is_child_data_file(rel, &r.path) && !is_child_entry(rel, &r.path))
        .map(|r| base_name(&r.path).to_owned())
        .collect();
    let mut files = Vec::new();
    for record in staged.iter().filter(|r| is_child_entry(rel, &r.path)) {
        let text = repo.git.blob(&record.sha).await.map_err(|e| e.to_string());
        files.push(FileEntry::from_text(
            base_name(&record.path).to_owned(),
            text,
        ));
    }
    let config_sha = staged
        .iter()
        .find(|r| base_name(&r.path) == CONFIG_FILE)
        .map(|r| r.sha.clone());
    let config = match config_sha {
        None => Config::load(&repo.dir).await?,
        Some(sha) => Config::parse(&repo.git.blob(&sha).await?, CONFIG_FILE)?,
    };
    let deleted_text = repo
        .git
        .out(&[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            "--diff-filter=D",
            "--",
            repo.scope(),
        ])
        .await?;
    let deleted = deleted_text
        .split('\0')
        .filter(|p| !p.is_empty() && is_child_entry(rel, p))
        .map(|p| stem_of(base_name(p)).to_owned())
        .collect();
    let symlinks = staged
        .iter()
        .filter(|r| r.mode == SYMLINK_MODE && is_child_data_file(rel, &r.path))
        .map(|r| base_name(&r.path).to_owned())
        .collect();
    Ok(Sources {
        config,
        files,
        strays,
        symlinks,
        deleted,
    })
}

async fn worktree_sources(repo: &Repo) -> Result<Sources, Error> {
    Ok(Sources {
        config: Config::load(&repo.dir).await?,
        files: read_files(&repo.dir).await,
        strays: stray_files(&repo.dir),
        symlinks: symlinked_files(&repo.dir),
        deleted: HashSet::new(),
    })
}

async fn tracked_here(repo: &Repo, rel: &str) -> Result<bool, Error> {
    if repo
        .git
        .object_type(&format!("HEAD:{rel}"))
        .await?
        .is_some()
    {
        return Ok(true);
    }
    Ok(repo.git.index_contains(repo.scope(), rel).await?)
}

fn full_text(error: &Error) -> String {
    let mut text = error.to_string();
    for help in error.help() {
        text.push(' ');
        text.push_str(&help);
    }
    text
}

pub async fn check_backlog(dir: &Utf8Path, staged: bool) -> Vec<Finding> {
    run_check(dir, staged, CheckDepth::Full).await
}

pub async fn check_errors(dir: &Utf8Path) -> Vec<Finding> {
    run_check(dir, false, CheckDepth::ErrorsOnly).await
}

async fn run_check(dir: &Utf8Path, staged: bool, depth: CheckDepth) -> Vec<Finding> {
    let repo = match Repo::open(dir).await {
        Ok(repo) => repo,
        Err(error) => return vec![Finding::new(Level::Error, "git", error.to_string())],
    };
    let sources = if staged {
        staged_sources(&repo).await
    } else {
        worktree_sources(&repo).await
    };
    let mut sources = match sources {
        Ok(sources) => sources,
        Err(error) => return vec![Finding::new(Level::Error, "config", full_text(&error))],
    };
    if let Err(error) = apply_conflicts(&repo, &mut sources).await {
        return vec![Finding::new(Level::Error, "git", full_text(&error))];
    }
    let hook = match missing_hook_finding(&repo, &sources.config, depth).await {
        Ok(hook) => hook,
        Err(error) => Some(Finding::new(
            Level::Error,
            Feature::GitHook.label(),
            full_text(&error),
        )),
    };
    match gather(&repo, sources, staged, depth).await {
        Ok(mut findings) => {
            findings.extend(hook);
            findings.sort();
            findings
        }
        Err(error) => vec![Finding::new(Level::Error, "git", full_text(&error))],
    }
}

async fn apply_conflicts(repo: &Repo, sources: &mut Sources) -> Result<(), Error> {
    let marked: Vec<String> = sources
        .files
        .iter()
        .filter(|file| file.conflicted)
        .map(|file| stem_of(&file.file).to_owned())
        .collect();
    for found in conflict::detect(repo, &marked).await? {
        sources.files.retain(|file| stem_of(&file.file) != found.id);
        sources.files.push(FileEntry::conflicted(
            format!("{}.{ENTRY_EXTENSION}", found.id),
            found.detail(),
        ));
    }
    Ok(())
}

fn ci_environment() -> bool {
    std::env::var("CI").is_ok_and(|value| !value.is_empty())
}

async fn missing_hook_finding(
    repo: &Repo,
    config: &Config,
    depth: CheckDepth,
) -> Result<Option<Finding>, Error> {
    if !config
        .install
        .as_ref()
        .is_some_and(|install| install.git_hook)
        || ci_environment()
    {
        return Ok(None);
    }
    let hook = git_hook::hook_path(&crate::init::hooks_dir(repo.root()).await?);
    match hook.symlink_metadata() {
        Ok(_) => Ok(None),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(match depth {
            CheckDepth::Full => Some(Finding::new(
                Level::Warning,
                Feature::GitHook.label(),
                "not installed in this clone; run backlog migrate",
            )),
            CheckDepth::ErrorsOnly => None,
        }),
        Err(source) => Err(Error::Io { path: hook, source }),
    }
}

fn outdated_findings(sources: &Sources) -> Vec<Finding> {
    let mut findings = Vec::new();
    for old in 1..LATEST {
        let count = sources
            .files
            .iter()
            .filter(|f| f.schema == Some(old))
            .count();
        if count > 0 {
            findings.push(Finding::new(
                Level::Warning,
                "schema",
                format!(
                    "{} on schema {old}, run `backlog migrate`",
                    crate::plural::entries(count)
                ),
            ));
        }
    }
    if sources.config.is_outdated() {
        findings.push(Finding::new(
            Level::Warning,
            CONFIG_FILE,
            format!(
                "config on schema {}, run `backlog migrate`",
                sources.config.schema
            ),
        ));
    }
    findings
}

async fn managed_file_findings(repo: &Repo, config: &Config) -> Vec<Finding> {
    let Some(install) = &config.install else {
        return Vec::new();
    };
    let Ok(files) = refresh::plan(repo.root(), &repo.rel, install).await else {
        return Vec::new();
    };
    files
        .into_iter()
        .filter_map(|file| {
            let message = match file.status {
                FileStatus::Update => {
                    format!("{} is out of date, run `backlog migrate`", file.path)
                }
                FileStatus::Modified => format!(
                    "{} is {}",
                    file.path,
                    file.note.as_deref().unwrap_or_default()
                ),
                FileStatus::UpToDate | FileStatus::Create | FileStatus::LeftUntouched => {
                    return None;
                }
            };
            Some(Finding::new(Level::Warning, file.feature.label(), message))
        })
        .collect()
}

async fn gather(
    repo: &Repo,
    sources: Sources,
    staged: bool,
    depth: CheckDepth,
) -> Result<Vec<Finding>, Error> {
    let all_refs = repo.git.pin_refs().await?;
    let refs: Vec<PinRef> = all_refs
        .iter()
        .filter(|r| r.commit.is_some())
        .cloned()
        .collect();
    let stems: HashSet<String> = sources
        .files
        .iter()
        .map(|f| stem_of(&f.file).to_owned())
        .collect();
    let ids: Vec<EntryId> = sources
        .files
        .iter()
        .filter_map(|f| f.outcome.as_ref().ok())
        .map(|e| e.id.clone())
        .collect();
    let mut findings: Vec<Finding> = Vec::new();
    for file in &sources.files {
        if let Err(message) = &file.outcome {
            findings.push(Finding::new(Level::Error, &file.file, message));
        }
    }
    match depth {
        CheckDepth::Full => {
            findings.extend(outdated_findings(&sources));
            findings.extend(managed_file_findings(repo, &sources.config).await);
        }
        CheckDepth::ErrorsOnly => {}
    }
    for stray in &sources.strays {
        findings.push(Finding::new(
            Level::Error,
            stray,
            format!("not an entry file: only <id>.{ENTRY_EXTENSION} files belong in the backlog directory"),
        ));
    }
    for link in &sources.symlinks {
        findings.push(Finding::new(
            Level::Error,
            link,
            "symlink: entries must be regular files, not links",
        ));
    }

    let parsed: Vec<(String, Entry)> = sources
        .files
        .iter()
        .filter_map(|f| f.outcome.as_ref().ok().map(|e| (f.file.clone(), e.clone())))
        .collect();
    let config = sources.config.clone();
    let scope = Arc::new(Scope::new(&config));
    let shared_ids: Arc<IdSet> = Arc::new(ids.iter().cloned().collect());
    let config = Arc::new(config);
    let repo_owned = repo.clone();
    let results = map_concurrent(parsed, GIT_CONCURRENCY, move |(file, entry)| {
        let repo = repo_owned.clone();
        let config = config.clone();
        let scope = scope.clone();
        let ids = Arc::clone(&shared_ids);
        async move {
            let context = EntryContext {
                config: &config,
                scope: &scope,
                ids: &ids,
                ignore_seal: false,
            };
            let found = entry_findings(&repo, &entry, stem_of(&file), &context, depth).await;
            (file, found)
        }
    })
    .await;
    for (file, found) in results {
        for (level, message) in found? {
            findings.push(Finding::new(level, &file, message));
        }
    }

    let loaded: Vec<Entry> = sources
        .files
        .iter()
        .filter_map(|f| f.outcome.as_ref().ok().cloned())
        .collect();
    findings.extend(pin_ref_findings(&refs));
    match depth {
        CheckDepth::Full => {
            findings.extend(retired_tag_findings(&sources.config, &loaded));
            findings.extend(pin_standing_findings(repo, &loaded, &refs).await?);
        }
        CheckDepth::ErrorsOnly => {}
    }

    let mut seen = HashSet::with_capacity(ids.len());
    let mut repeated = HashSet::new();
    for id in &ids {
        if !seen.insert(id) {
            repeated.insert(id.clone());
        }
    }
    for id in repeated {
        findings.push(Finding::new(
            Level::Error,
            id.as_str(),
            "id is used by more than one entry",
        ));
    }
    for cycle in find_cycles(&loaded) {
        let path: Vec<&str> = cycle.iter().map(EntryId::as_str).collect();
        findings.push(Finding::new(
            Level::Error,
            path[0],
            format!(
                "blocked_by: dependency cycle {} -> {}",
                path.join(" -> "),
                path[0]
            ),
        ));
    }
    for legacy in legacy_refs(&all_refs) {
        findings.push(Finding::new(
            Level::Error,
            id_ref(&legacy.id),
            format!("legacy pin ref; {MIGRATE_HINT}"),
        ));
    }
    for id in pinned_ids(&refs)
        .into_iter()
        .filter(|id| !stems.contains(id))
    {
        let rel = repo.entry_rel(&id);
        let deleted = sources.deleted.contains(&id);
        if !(deleted || (!staged && tracked_here(repo, &rel).await?)) {
            continue;
        }
        let place = id_ref(&id);
        if pins_held_elsewhere(repo, &id).await? {
            match depth {
                CheckDepth::Full => {
                    let state = if deleted {
                        "the staged change deletes"
                    } else {
                        "this checkout deletes"
                    };
                    findings.push(Finding::new(
                        Level::Warning,
                        place,
                        format!(
                            "{state} entry {id}; its pin refs are kept because another branch or worktree still names them; commit the deletion, or undo it with `git restore --staged --worktree {rel}`"
                        ),
                    ));
                }
                CheckDepth::ErrorsOnly => {}
            }
        } else if deleted {
            findings.push(Finding::new(
                Level::Error,
                place,
                format!(
                    "the staged change deletes entry {id} but its pin ref still exists; restore it with `git restore --staged --worktree {rel}`"
                ),
            ));
        } else {
            findings.push(Finding::new(
                Level::Error,
                place,
                format!("the entry file {rel} is missing but this branch tracks it; restore it with `git restore {rel}`"),
            ));
        }
    }
    findings.sort();
    Ok(findings)
}
