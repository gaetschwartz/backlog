use std::collections::HashSet;

use camino::Utf8Path;
use jiff::Timestamp;

use crate::config::Config;
use crate::deps::dependents_of;
use crate::display::EntryLine;
use crate::duplicates::{find_duplicate, overlap_notes};
use crate::entry::{CommitSha, EntryId, IdSet, Location};
use crate::error::Error;
use crate::ids;
use crate::lock::with_entry_lock;
use crate::pathspec::PathBase;
use crate::refs::{pin_ref, pinned_ids, reject_legacy_refs, unpin_unheld};
use crate::repin::choose_pin;
use crate::repo::Repo;
use crate::resolve::map_to_head;
use crate::schema::{Entry, LATEST, peek_schema};
use crate::scope::Scope;
use crate::store::{
    entry_ids_on_disk, entry_path, find_entry, new_id, parse_entry, read_all, write_entry,
};
use crate::vocab::{OutOfScope, normalize_tags};

pub struct NewEntry<'a> {
    pub tags: &'a [String],
    pub priority: i64,
    pub blocked_by: &'a [String],
    pub note: &'a str,
    pub locations: &'a [String],
    pub cwd: &'a Utf8Path,
    pub infer: bool,
    pub allow_duplicate: bool,
}

pub struct Created {
    pub id: EntryId,
    pub line: EntryLine,
    pub rewritten: Vec<Location>,
    pub notes: Vec<String>,
    pub tags: Vec<String>,
    pub inferred: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn missing_tags(config: &Config, given: usize) -> Error {
    let allowed = match &config.tags {
        Some(vocabulary) => format!("allowed tags: {}", vocabulary.names().join(", ")),
        None => "any tag name is allowed: lowercase letters, digits, `_` and `-`".to_owned(),
    };
    Error::usage_with_help(
        format!(
            "at least {} tag(s) required, got {given} (none could be inferred from the locations); pass --tags a,b",
            config.tags_required
        ),
        allowed,
    )
}

pub fn scope_outcome(
    scope: &Scope,
    tags: &[String],
    locations: &[Location],
) -> (Vec<String>, Vec<String>) {
    let mut denied = Vec::new();
    let mut warned = Vec::new();
    for violation in scope.violations(tags, locations) {
        match violation.policy {
            OutOfScope::Allow => {}
            OutOfScope::Warn => warned.push(violation.message()),
            OutOfScope::Deny => denied.push(violation.message()),
        }
    }
    (denied, warned)
}

pub(crate) fn whole_second_now() -> Timestamp {
    Timestamp::from_second(Timestamp::now().as_second()).unwrap_or_else(|_| Timestamp::now())
}

pub async fn create_entry(repo: &Repo, new: &NewEntry<'_>) -> Result<Created, Error> {
    let config = Config::load(&repo.dir).await?;
    reject_legacy_refs(repo).await?;
    if new.locations.is_empty() {
        return Err(Error::usage_with_help(
            "at least one location is required",
            "path[:start[-end]]",
        ));
    }
    let blockers = ids::resolve_blockers(&repo.dir, new.blocked_by)?;
    let resolved = PathBase::new(Some(repo.root()), new.cwd)
        .resolve(&repo.git, new.locations)
        .await?
        .map_err(|problems| Error::CannotCreate { problems })?;
    let mapped = map_to_head(&repo.git, &resolved.locations)
        .await?
        .map_err(|problems| Error::CannotCreate { problems })?;
    let parsed = mapped.locations;
    let existing = read_all(&repo.dir).await?;
    if !new.allow_duplicate
        && let Some(same) = find_duplicate(&existing, new.note, &parsed)
    {
        return Err(Error::AlreadyRecorded {
            id: same.id.to_string(),
            priority: same.priority,
        });
    }
    let mut notes = mapped.notes;
    notes.extend(overlap_notes(&existing, &parsed));
    let explicit = normalize_tags(new.tags).map_err(|problems| Error::CannotCreate { problems })?;
    let scope = Scope::new(&config);
    let inferred: Vec<String> = if new.infer {
        scope
            .infer(&parsed)
            .into_iter()
            .filter(|tag| !explicit.contains(tag))
            .collect()
    } else {
        Vec::new()
    };
    let mut combined = explicit;
    combined.extend(inferred.iter().cloned());
    let tags = normalize_tags(&combined).map_err(|problems| Error::CannotCreate { problems })?;
    if tags.len() < config.tags_required {
        return Err(missing_tags(&config, tags.len()));
    }
    let ids: IdSet = existing.iter().map(|e| e.id.clone()).collect();
    let mut taken: HashSet<String> = entry_ids_on_disk(&repo.dir).into_iter().collect();
    taken.extend(pinned_ids(&repo.git.pin_refs().await?));
    let id = new_id(&taken)?;
    let pin = choose_pin(repo, &parsed).await?;
    let commit = pin.sha.clone();
    let entry = Entry {
        schema: LATEST,
        id: id.clone(),
        added: whole_second_now(),
        added_at_commit: CommitSha::new(commit.clone()),
        tags: tags.clone(),
        priority: new.priority,
        note: new.note.to_owned(),
        blocked_by: blockers.iter().map(EntryId::new).collect(),
        seal: String::new(),
        locations: parsed.clone(),
        resolution: None,
    }
    .sealed();
    let options = config.strict_validation(Some(&ids), false);
    let mut problems = entry.validate(&options);
    let (denied, warnings) = scope_outcome(&scope, &tags, &parsed);
    problems.extend(denied);
    if !problems.is_empty() {
        return Err(Error::CannotCreate { problems });
    }
    with_entry_lock(repo, id.as_str(), async {
        let path = entry_path(&repo.dir, id.as_str())?;
        if path.exists() {
            return Err(Error::AlreadyExists { id: id.to_string() });
        }
        write_entry(&repo.dir, &entry).await?;
        if let Err(error) = pin_ref(repo, id.as_str(), &commit).await {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(error);
        }
        Ok(())
    })
    .await?;
    pin.announce();
    Ok(Created {
        line: EntryLine::new(&id, new.priority, new.note),
        id,
        rewritten: resolved.rewritten,
        notes,
        tags,
        inferred,
        warnings,
    })
}

pub struct Removed {
    pub id: String,
    pub kept: Vec<String>,
    pub dependents: Vec<String>,
    pub unparseable: bool,
    pub line: Option<EntryLine>,
    pub staged: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Condition {
    Usable,
    Unparseable,
}

async fn inspect(repo: &Repo, id: &str) -> Result<Condition, Error> {
    let path = entry_path(&repo.dir, id)?;
    let metadata = match tokio::fs::symlink_metadata(&path).await {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::UnknownId { id: id.to_owned() });
        }
        Err(source) => return Err(Error::Io { path, source }),
    };
    if metadata.is_dir() {
        return Err(Error::usage(format!(
            "{path} is a directory, not an entry file"
        )));
    }
    let Some(text) = tokio::fs::read(&path)
        .await
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Ok(Condition::Unparseable);
    };
    if parse_entry(&text).is_ok() {
        return Ok(Condition::Usable);
    }
    match peek_schema(&text) {
        Ok(found) if found > LATEST => Err(Error::UnsupportedEntries {
            count: 1,
            files: format!("{id}.toml"),
        }),
        Ok(_) | Err(_) => Ok(Condition::Unparseable),
    }
}

async fn verify_removable(repo: &Repo, id: &str, force: bool) -> Result<Condition, Error> {
    match inspect(repo, id).await? {
        Condition::Usable => Ok(Condition::Usable),
        Condition::Unparseable if force => Ok(Condition::Unparseable),
        Condition::Unparseable => Err(Error::NotAnEntryFile { id: id.to_owned() }),
    }
}

pub async fn remove_entries(
    repo: &Repo,
    inputs: &[String],
    force: bool,
) -> Result<Vec<Removed>, Error> {
    let ids = ids::resolve_all(&repo.dir, inputs)?;
    for id in &ids {
        verify_removable(repo, id, force).await?;
    }
    reject_legacy_refs(repo).await?;
    let entries = read_all(&repo.dir).await?;
    let going: Vec<EntryId> = ids.iter().map(EntryId::new).collect();
    let mut removed = Vec::with_capacity(ids.len());
    for id in &ids {
        let dependents = dependents_of(&entries, &EntryId::new(id), &going)
            .iter()
            .map(ToString::to_string)
            .collect();
        let (kept, condition, line, staged) = with_entry_lock(repo, id, async {
            let condition = verify_removable(repo, id, force).await?;
            let line = match condition {
                Condition::Usable => {
                    let entry = find_entry(&repo.dir, id).await?;
                    Some(EntryLine::new(&entry.id, entry.priority, &entry.note))
                }
                Condition::Unparseable => None,
            };
            let kept = unpin_unheld(repo, id).await?;
            let path = entry_path(&repo.dir, id)?;
            tokio::fs::remove_file(&path)
                .await
                .map_err(|source| Error::Io { path, source })?;
            let staged = crate::conflict::stage_deletion(repo, id).await?;
            Ok((kept, condition, line, staged))
        })
        .await?;
        removed.push(Removed {
            id: id.clone(),
            kept,
            dependents,
            unparseable: condition == Condition::Unparseable,
            line,
            staged,
        });
    }
    Ok(removed)
}
