use crate::error::Error;
use crate::lock::with_entry_lock;
use crate::ops::whole_second_now;
use crate::repo::Repo;
use crate::schema::{Entry, Resolution};
use crate::store::{find_entry, write_entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Applied,
    Unchanged,
}

pub struct Outcome {
    pub id: String,
    pub result: Result<Transition, Error>,
}

async fn load_sealed(repo: &Repo, id: &str) -> Result<Entry, Error> {
    let entry = find_entry(&repo.dir, id).await?;
    if entry.seal_valid() {
        Ok(entry)
    } else {
        Err(Error::SealMismatch { id: id.to_owned() })
    }
}

async fn resolve_locked(repo: &Repo, id: &str, note: Option<&str>) -> Result<Transition, Error> {
    let mut entry = load_sealed(repo, id).await?;
    if entry.resolution.is_some() {
        return Ok(Transition::Unchanged);
    }
    let commit = repo.git.head_sha().await?;
    entry.resolution = Some(Resolution {
        resolved: whole_second_now(),
        resolved_at_commit: crate::entry::CommitSha::new(commit),
        note: note.map(str::to_owned),
    });
    write_entry(&repo.dir, &entry).await?;
    Ok(Transition::Applied)
}

async fn reopen_locked(repo: &Repo, id: &str) -> Result<Transition, Error> {
    let mut entry = load_sealed(repo, id).await?;
    if entry.resolution.is_none() {
        return Ok(Transition::Unchanged);
    }
    entry.resolution = None;
    write_entry(&repo.dir, &entry).await?;
    Ok(Transition::Applied)
}

pub async fn resolve_entries(repo: &Repo, ids: &[String], note: Option<&str>) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(ids.len());
    for id in ids {
        let result = with_entry_lock(repo, id, resolve_locked(repo, id, note)).await;
        outcomes.push(Outcome {
            id: id.clone(),
            result,
        });
    }
    outcomes
}

pub async fn reopen_entries(repo: &Repo, ids: &[String]) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(ids.len());
    for id in ids {
        let result = with_entry_lock(repo, id, reopen_locked(repo, id)).await;
        outcomes.push(Outcome {
            id: id.clone(),
            result,
        });
    }
    outcomes
}
