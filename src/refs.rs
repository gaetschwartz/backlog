use std::collections::HashSet;

use crate::conc::{GIT_CONCURRENCY, map_concurrent};
use crate::entry::{entry_ref, id_ref, is_full_commit, is_valid_id};
use crate::error::Error;
use crate::git::PinRef;
use crate::repo::Repo;
use crate::schema::Entry;
use crate::store::{entry_path, is_entry_name, parse_entry, read_files};

pub const STAGING_PREFIX: &str = "refs/backlog-migrate/";

pub fn legacy_refs(refs: &[PinRef]) -> impl Iterator<Item = &PinRef> {
    refs.iter().filter(|r| r.commit.is_none())
}

pub fn pinned_commits<'a>(refs: &'a [PinRef], id: &'a str) -> impl Iterator<Item = &'a str> {
    refs.iter()
        .filter(move |r| r.id == id)
        .filter_map(|r| r.commit.as_deref())
}

pub fn pinned_ids(refs: &[PinRef]) -> Vec<String> {
    let mut seen = HashSet::with_capacity(refs.len());
    refs.iter()
        .filter(|r| r.commit.is_some())
        .filter(|r| seen.insert(r.id.clone()))
        .map(|r| r.id.clone())
        .collect()
}

pub async fn reject_legacy_refs(repo: &Repo) -> Result<(), Error> {
    let refs = repo.git.pin_refs().await?;
    let legacy: Vec<String> = legacy_refs(&refs).map(|r| id_ref(&r.id)).collect();
    if legacy.is_empty() {
        Ok(())
    } else {
        Err(Error::LegacyRefs {
            refs: legacy.join(", "),
        })
    }
}

pub async fn pin_ref(repo: &Repo, id: &str, commit: &str) -> Result<(), Error> {
    repo.git.update_ref(&entry_ref(id, commit), commit).await?;
    Ok(())
}

pub async fn unpin_unheld(repo: &Repo, id: &str) -> Result<Vec<String>, Error> {
    let others = repo.git.other_revisions().await?;
    let rel = repo.entry_rel(id);
    let refs = repo.git.pin_refs().await?;
    let mut kept = Vec::new();
    for commit in pinned_commits(&refs, id) {
        if repo.git.revisions_naming(&rel, commit, &others).await? {
            kept.push(entry_ref(id, commit));
        } else {
            repo.git.delete_ref(&entry_ref(id, commit)).await?;
        }
    }
    Ok(kept)
}

pub async fn pins_held_elsewhere(repo: &Repo, id: &str) -> Result<bool, Error> {
    let refs = repo.git.pin_refs().await?;
    let commits: Vec<&str> = pinned_commits(&refs, id).collect();
    if commits.is_empty() {
        return Ok(false);
    }
    let others = repo.git.other_revisions().await?;
    let rel = repo.entry_rel(id);
    for commit in commits {
        if !repo.git.revisions_naming(&rel, commit, &others).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Orphan {
    pub id: String,
    pub commit: String,
}

pub async fn orphan_pin_refs(repo: &Repo) -> Result<Vec<Orphan>, Error> {
    let revisions = repo.git.all_revisions().await?;
    let candidates: Vec<(String, String)> = repo
        .git
        .pin_refs()
        .await?
        .into_iter()
        .filter_map(|r| r.commit.map(|c| (r.id, c)))
        .collect();
    let repo_owned = repo.clone();
    let verdicts = map_concurrent(candidates.clone(), GIT_CONCURRENCY, move |(id, commit)| {
        let repo = repo_owned.clone();
        let revisions = revisions.clone();
        async move { is_orphan(&repo, &id, &commit, &revisions).await }
    })
    .await;
    let mut orphans = Vec::new();
    for ((id, commit), verdict) in candidates.into_iter().zip(verdicts) {
        if verdict? {
            orphans.push(Orphan { id, commit });
        }
    }
    Ok(orphans)
}

async fn is_orphan(
    repo: &Repo,
    id: &str,
    commit: &str,
    revisions: &[String],
) -> Result<bool, Error> {
    let Ok(path) = entry_path(&repo.dir, id) else {
        return Ok(false);
    };
    if tokio::fs::read_to_string(&path)
        .await
        .is_ok_and(|text| text.contains(commit))
    {
        return Ok(false);
    }
    let rel = repo.entry_rel(id);
    let staged = repo
        .git
        .run(&["cat-file", "blob", &format!(":{rel}")])
        .await?;
    if staged.stdout.contains(commit) {
        return Ok(false);
    }
    Ok(!repo.git.revisions_naming(&rel, commit, revisions).await?)
}

pub async fn tracked_version(repo: &Repo, rel: &str) -> Result<Option<Entry>, Error> {
    let output = repo.git.run(&["show", &format!("HEAD:{rel}")]).await?;
    if !output.success {
        return Ok(None);
    }
    Ok(parse_entry(&output.stdout).ok())
}

#[derive(Clone, Debug)]
pub struct Converted {
    pub id: String,
    pub sha: String,
}

pub async fn convert_flat_refs(repo: &Repo) -> Result<Vec<Converted>, Error> {
    let refs = repo.git.pin_refs().await?;
    for legacy in legacy_refs(&refs) {
        repo.git
            .update_ref(&format!("{STAGING_PREFIX}{}", legacy.id), &legacy.sha)
            .await?;
        repo.git
            .delete_ref_checked(&id_ref(&legacy.id), &legacy.sha)
            .await?;
    }
    let text = repo
        .git
        .out(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            STAGING_PREFIX,
        ])
        .await?;
    let mut converted = Vec::new();
    for line in text.lines() {
        let Some((name, sha)) = line.split_once(' ') else {
            continue;
        };
        let Some(id) = name.strip_prefix(STAGING_PREFIX) else {
            continue;
        };
        repo.git.update_ref(&entry_ref(id, sha), sha).await?;
        repo.git
            .delete_ref(&format!("{STAGING_PREFIX}{id}"))
            .await?;
        converted.push(Converted {
            id: id.to_owned(),
            sha: sha.to_owned(),
        });
    }
    Ok(converted)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairStatus {
    Fine,
    Created,
    Unrepairable,
}

pub struct Repaired {
    pub id: String,
    pub commit: String,
    pub status: RepairStatus,
}

pub async fn repair_refs(repo: &Repo, dry: bool) -> Result<Vec<Repaired>, Error> {
    let mut tracked: Vec<(String, String)> = Vec::new();
    for file in read_files(&repo.dir).await {
        if let Ok(entry) = file.outcome {
            tracked.push((entry.id.to_string(), entry.added_at_commit.to_string()));
        }
    }
    for record in repo.git.index_records(repo.scope()).await? {
        let (parent, name) = record.path.rsplit_once('/').unwrap_or(("", &record.path));
        if parent != repo.rel || !is_entry_name(name) {
            continue;
        }
        let Ok(text) = repo.git.blob(&record.sha).await else {
            continue;
        };
        if let Ok(entry) = parse_entry(&text) {
            tracked.push((entry.id.to_string(), entry.added_at_commit.to_string()));
        }
    }
    let mut seen = HashSet::with_capacity(tracked.len());
    tracked.retain(|pair| is_valid_id(&pair.0) && seen.insert(pair.clone()));
    let existing = repo.git.pin_refs().await?;
    let mut results = Vec::with_capacity(tracked.len());
    for (id, commit) in tracked {
        let status = if existing
            .iter()
            .any(|r| r.id == id && r.commit.as_deref() == Some(&commit))
        {
            RepairStatus::Fine
        } else if !is_full_commit(&commit) || !repo.git.commit_exists(&commit).await? {
            RepairStatus::Unrepairable
        } else {
            if !dry {
                pin_ref(repo, &id, &commit).await?;
            }
            RepairStatus::Created
        };
        results.push(Repaired { id, commit, status });
    }
    Ok(results)
}
