use crate::config::Config;
use crate::display::EntryLine;
use crate::error::Error;
use crate::ids;
use crate::lock::with_entry_lock;
use crate::ops::whole_second_now;
use crate::repo::Repo;
use crate::schema::{Entry, Resolution};
use crate::store::{find_entry, write_entry};
use crate::vocab::normalize_tags;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Applied,
    Unchanged,
}

pub struct Done {
    pub transition: Transition,
    pub line: EntryLine,
}

impl Done {
    fn new(transition: Transition, entry: &Entry) -> Self {
        Self {
            transition,
            line: EntryLine::new(&entry.id, entry.priority, &entry.note),
        }
    }
}

pub struct Outcome {
    pub id: String,
    pub result: Result<Done, Error>,
}

async fn load_sealed(repo: &Repo, id: &str) -> Result<Entry, Error> {
    let entry = find_entry(&repo.dir, id).await?;
    if entry.seal_valid() {
        Ok(entry)
    } else {
        Err(Error::SealMismatch { id: id.to_owned() })
    }
}

async fn refuse_invalid(repo: &Repo, entry: &Entry) -> Result<(), Error> {
    let config = Config::load(&repo.dir).await?;
    let problems = entry.validate(&config.validation(None, true));
    if problems.is_empty() {
        Ok(())
    } else {
        Err(Error::CannotReseal {
            id: entry.id.to_string(),
            problems,
        })
    }
}

async fn resolve_locked(repo: &Repo, id: &str, note: Option<&str>) -> Result<Done, Error> {
    let mut entry = load_sealed(repo, id).await?;
    if entry.resolution.is_some() {
        return Ok(Done::new(Transition::Unchanged, &entry));
    }
    let commit = repo.git.head_sha().await?;
    entry.resolution = Some(Resolution {
        resolved: whole_second_now(),
        resolved_at_commit: crate::entry::CommitSha::new(commit),
        note: note.map(str::to_owned),
    });
    refuse_invalid(repo, &entry).await?;
    write_entry(&repo.dir, &entry).await?;
    Ok(Done::new(Transition::Applied, &entry))
}

async fn reopen_locked(repo: &Repo, id: &str) -> Result<Done, Error> {
    let mut entry = load_sealed(repo, id).await?;
    if entry.resolution.is_none() {
        return Ok(Done::new(Transition::Unchanged, &entry));
    }
    entry.resolution = None;
    refuse_invalid(repo, &entry).await?;
    write_entry(&repo.dir, &entry).await?;
    Ok(Done::new(Transition::Applied, &entry))
}

async fn retag_locked(repo: &Repo, id: &str, old: &str, new: &str) -> Result<Done, Error> {
    let mut entry = load_sealed(repo, id).await?;
    if !entry.tags.iter().any(|tag| tag == old) {
        return Ok(Done::new(Transition::Unchanged, &entry));
    }
    let renamed: Vec<String> = entry
        .tags
        .iter()
        .map(|tag| {
            if tag == old {
                new.to_owned()
            } else {
                tag.clone()
            }
        })
        .collect();
    entry.tags = normalize_tags(&renamed).map_err(|problems| Error::CannotReseal {
        id: id.to_owned(),
        problems,
    })?;
    refuse_invalid(repo, &entry).await?;
    write_entry(&repo.dir, &entry).await?;
    Ok(Done::new(Transition::Applied, &entry))
}

pub async fn retag_entries(repo: &Repo, ids: &[String], old: &str, new: &str) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(ids.len());
    for id in ids {
        let result = with_entry_lock(repo, id, retag_locked(repo, id, old, new)).await;
        outcomes.push(Outcome {
            id: id.clone(),
            result,
        });
    }
    outcomes
}

pub async fn resolve_entries(repo: &Repo, inputs: &[String], note: Option<&str>) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(inputs.len());
    for input in inputs {
        let (id, result) = match ids::resolve(&repo.dir, input) {
            Ok(id) => {
                let result = with_entry_lock(repo, &id, resolve_locked(repo, &id, note)).await;
                (id, result)
            }
            Err(error) => (input.clone(), Err(error)),
        };
        outcomes.push(Outcome { id, result });
    }
    outcomes
}

pub async fn reopen_entries(repo: &Repo, inputs: &[String]) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(inputs.len());
    for input in inputs {
        let (id, result) = match ids::resolve(&repo.dir, input) {
            Ok(id) => {
                let result = with_entry_lock(repo, &id, reopen_locked(repo, &id)).await;
                (id, result)
            }
            Err(error) => (input.clone(), Err(error)),
        };
        outcomes.push(Outcome { id, result });
    }
    outcomes
}
