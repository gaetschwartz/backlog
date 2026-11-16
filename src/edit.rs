use camino::Utf8PathBuf;

use crate::check::{CheckDepth, EntryContext, Level, entry_findings};
use crate::config::Config;
use crate::deps::{cycle_problems, cycle_through};
use crate::entry::{CommitSha, EntryId, IdSet, Location};
use crate::error::Error;
use crate::ids;
use crate::lock::with_entry_lock;
use crate::ops::scope_outcome;
use crate::pathspec::PathBase;
use crate::refs::{pin_ref, pinned_commits, reject_legacy_refs, tracked_version};
use crate::repin::choose_pin;
use crate::repo::Repo;
use crate::resolve::map_to_head;
use crate::schema::Entry;
use crate::scope::Scope;
use crate::store::{
    entry_path, find_entry, parse_entry, read_all, read_files, write_atomic, write_entry,
};
use crate::vocab::{added_tag_problems, normalize_tags};

#[derive(Clone, Default)]
pub struct Changes {
    pub tags: Option<Vec<String>>,
    pub priority: Option<i64>,
    pub note: Option<String>,
    pub blocked_by: Option<Vec<String>>,
    pub locations: Option<Vec<String>>,
    pub cwd: Utf8PathBuf,
}

pub struct Edited {
    pub entry: Entry,
    pub rewritten: Vec<Location>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

pub async fn edit_entry(repo: &Repo, input: &str, changes: &Changes) -> Result<Edited, Error> {
    let id = ids::resolve(&repo.dir, input)?;
    let mut changes = changes.clone();
    if changes.locations.is_some() {
        reject_legacy_refs(repo).await?;
    }
    changes.blocked_by = changes
        .blocked_by
        .take()
        .map(|given| ids::resolve_blockers(&repo.dir, &given))
        .transpose()?;
    with_entry_lock(repo, &id, edit_locked(repo, &id, &changes)).await
}

async fn edit_locked(repo: &Repo, id: &str, changes: &Changes) -> Result<Edited, Error> {
    let config = Config::load(&repo.dir).await?;
    let current = find_entry(&repo.dir, id).await?;
    if !current.seal_valid() {
        return Err(Error::SealMismatch { id: id.to_owned() });
    }
    let patch_empty = changes.tags.is_none()
        && changes.priority.is_none()
        && changes.note.is_none()
        && changes.blocked_by.is_none();
    if patch_empty && changes.locations.is_none() {
        return Err(Error::NothingToEdit);
    }
    let mut rewritten = Vec::new();
    let mut notes = Vec::new();
    let mut locations: Option<Vec<Location>> = None;
    if let Some(specs) = &changes.locations {
        if specs.is_empty() {
            return Err(Error::CannotEdit {
                problems: vec!["at least one location is required".to_owned()],
            });
        }
        let base = PathBase::new(Some(repo.root()), &changes.cwd);
        let resolved = base
            .resolve(&repo.git, specs)
            .await?
            .map_err(|problems| Error::CannotEdit { problems })?;
        let mapped = map_to_head(&repo.git, &resolved.locations)
            .await?
            .map_err(|problems| Error::CannotEdit { problems })?;
        rewritten = resolved.rewritten;
        notes = mapped.notes;
        locations = Some(mapped.locations);
    }
    let head = match &locations {
        Some(locations) => Some(choose_pin(repo, locations).await?),
        None => None,
    };
    let mut edited = current.clone();
    if let Some(tags) = &changes.tags {
        edited.tags = normalize_tags(tags).map_err(|problems| Error::CannotEdit { problems })?;
    }
    if let Some(priority) = changes.priority {
        edited.priority = priority;
    }
    if let Some(note) = &changes.note {
        edited.note.clone_from(note);
    }
    if let Some(blocked_by) = &changes.blocked_by {
        edited.blocked_by = blocked_by.iter().map(EntryId::new).collect();
    }
    if let (Some(locations), Some(head)) = (locations, &head) {
        edited.locations = locations;
        edited.added_at_commit = CommitSha::new(head.sha.clone());
    }
    let others = read_all(&repo.dir).await?;
    let ids: IdSet = others.iter().map(|e| e.id.clone()).collect();
    let options = config.validation(Some(&ids), false);
    let sealed = edited.sealed();
    let mut problems = sealed.validate(&options);
    problems.extend(added_tag_problems(
        config.tags.as_ref(),
        &sealed.tags,
        &current.tags,
    ));
    if changes.blocked_by.is_some() {
        problems.extend(cycle_check(others, &sealed));
    }
    let mut warnings = Vec::new();
    if changes.tags.is_some() || changes.locations.is_some() {
        let scope = Scope::new(&config);
        let (denied, warned) = scope_outcome(&scope, &sealed.tags, &sealed.locations);
        problems.extend(denied);
        warnings = warned;
    }
    if !problems.is_empty() {
        return Err(Error::CannotEdit { problems });
    }
    let path = entry_path(&repo.dir, id)?;
    let backup = tokio::fs::read_to_string(&path)
        .await
        .map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
    write_entry(&repo.dir, &sealed).await?;
    if head.is_some() && sealed.added_at_commit != current.added_at_commit {
        if let Err(error) = pin_ref(repo, id, sealed.added_at_commit.as_str()).await {
            write_atomic(&path, &backup).await?;
            return Err(error);
        }
    }
    if let Some(pin) = &head {
        pin.announce();
    }
    Ok(Edited {
        entry: sealed,
        rewritten,
        notes,
        warnings,
    })
}

fn cycle_check(mut entries: Vec<Entry>, edited: &Entry) -> Vec<String> {
    entries.retain(|e| e.id != edited.id);
    entries.push(edited.clone());
    cycle_through(&entries, &edited.id)
        .map(|cycle| cycle_problems(&cycle, &edited.id))
        .unwrap_or_default()
}

pub struct Adopted {
    pub entry: Entry,
    pub warnings: Vec<String>,
}

pub async fn adopt_entry(repo: &Repo, input: &str) -> Result<Adopted, Error> {
    let id = ids::resolve(&repo.dir, input)?;
    reject_legacy_refs(repo).await?;
    with_entry_lock(repo, &id, adopt_locked(repo, &id)).await
}

fn identity_problems(entry: &Entry, tracked: Option<&Entry>, pinned: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    if tracked.is_some_and(|t| entry.added != t.added) {
        problems.push("added: cannot differ from the version tracked at HEAD".to_owned());
    }
    if !pinned.is_empty() {
        if !pinned.contains(&entry.added_at_commit.as_str()) {
            let shown: Vec<&str> = pinned
                .iter()
                .map(|c| c.get(..crate::entry::SHORT_SHA).unwrap_or(c))
                .collect();
            problems.push(format!(
                "added_at_commit: must be one of the commits pinned for this entry ({})",
                shown.join(", ")
            ));
        }
    } else if tracked.is_some_and(|t| entry.added_at_commit != t.added_at_commit) {
        problems.push("added_at_commit: cannot differ from the version tracked at HEAD".to_owned());
    }
    problems
}

async fn adopt_locked(repo: &Repo, id: &str) -> Result<Adopted, Error> {
    let config = Config::load(&repo.dir).await?;
    let path = entry_path(&repo.dir, id)?;
    if !path.exists() {
        return Err(Error::UnknownId { id: id.to_owned() });
    }
    let text = tokio::fs::read_to_string(&path)
        .await
        .map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
    let entry = parse_entry(&text).map_err(|message| Error::CannotAdopt {
        id: id.to_owned(),
        problems: vec![format!("cannot parse {id}.toml: {message}")],
    })?;
    let others: Vec<Entry> = read_files(&repo.dir)
        .await
        .into_iter()
        .filter_map(|f| f.outcome.ok())
        .collect();
    let ids: IdSet = others.iter().map(|e| e.id.clone()).collect();
    let refs = repo.git.pin_refs().await?;
    let scope = Scope::new(&config);
    let context = EntryContext {
        config: &config,
        scope: &scope,
        ids: &ids,
        ignore_seal: true,
    };
    let findings = entry_findings(repo, &entry, id, &context, CheckDepth::Full).await?;
    let tracked = tracked_version(repo, &repo.entry_rel(id)).await?;
    let vocabulary = added_tag_problems(
        config.tags.as_ref(),
        &entry.tags,
        tracked.as_ref().map_or(&[][..], |t| t.tags.as_slice()),
    );
    let pinned: Vec<&str> = pinned_commits(&refs, id).collect();
    let has_errors = findings.iter().any(|(level, _)| *level == Level::Error);
    let identity = if has_errors {
        Vec::new()
    } else {
        identity_problems(&entry, tracked.as_ref(), &pinned)
    };
    let cycle = if has_errors
        || tracked
            .as_ref()
            .is_some_and(|t| t.blocked_by == entry.blocked_by)
    {
        Vec::new()
    } else {
        cycle_check(others, &entry)
    };
    let errors: Vec<String> = findings
        .iter()
        .filter(|(level, _)| *level == Level::Error)
        .map(|(_, m)| m.clone())
        .chain(vocabulary)
        .chain(identity)
        .chain(cycle)
        .collect();
    if !errors.is_empty() {
        return Err(Error::CannotAdopt {
            id: id.to_owned(),
            problems: errors,
        });
    }
    let mut warnings: Vec<String> = findings
        .into_iter()
        .filter(|(level, _)| *level == Level::Warning)
        .map(|(_, m)| m)
        .collect();
    if tracked.is_none() && pinned.is_empty() {
        warnings.push(
            "neither tracked at HEAD nor pinned: id, added and added_at_commit could not be compared with anything"
                .to_owned(),
        );
    }
    let sealed = write_entry(&repo.dir, &entry).await?;
    Ok(Adopted {
        entry: sealed,
        warnings,
    })
}
