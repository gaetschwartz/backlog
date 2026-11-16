use std::collections::HashSet;

use crate::conc::{GIT_CONCURRENCY, map_concurrent};
use crate::entry::{entry_ref, id_ref, is_full_commit, is_valid_id};
use crate::error::Error;
use crate::git::{Git, PinRef};
use crate::repo::Repo;
use crate::schema::Entry;
use crate::store::{entry_ids_on_disk, is_entry_name, parse_entry, read_files, stem_of};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinStanding {
    MissingCommit,
    OffRemote,
    Settled,
}

pub async fn has_remote_branches(repo: &Repo) -> Result<bool, Error> {
    Ok(!repo.git.remote_tips().await?.is_empty())
}

#[derive(Debug, Default)]
pub struct RemoteStanding {
    off_remote: HashSet<String>,
}

impl RemoteStanding {
    pub async fn classify<'a>(
        repo: &Repo,
        commits: impl IntoIterator<Item = &'a str>,
        remotes: bool,
    ) -> Result<Self, Error> {
        if !remotes {
            return Ok(Self::default());
        }
        let mut seen = HashSet::new();
        let mut present: Vec<(&str, String)> = Vec::new();
        for commit in commits {
            if !seen.insert(commit) || !repo.git.commit_exists(commit).await? {
                continue;
            }
            let full = if is_full_commit(commit) {
                Some(commit.to_owned())
            } else {
                repo.git.commit_of(commit).await?
            };
            present.extend(full.map(|full| (commit, full)));
        }
        let mut distinct = HashSet::new();
        let batch: Vec<&str> = present
            .iter()
            .map(|(_, full)| full.as_str())
            .filter(|full| distinct.insert(*full))
            .collect();
        if batch.is_empty() {
            return Ok(Self::default());
        }
        let off = repo.git.commits_off_remote(&batch).await?;
        let off_remote = present
            .into_iter()
            .filter(|(_, full)| off.contains(full))
            .map(|(commit, _)| commit.to_owned())
            .collect();
        Ok(Self { off_remote })
    }

    pub fn is_off_remote(&self, commit: &str) -> bool {
        self.off_remote.contains(commit)
    }

    pub async fn of(&self, repo: &Repo, commit: &str, remotes: bool) -> Result<PinStanding, Error> {
        if !repo.git.commit_exists(commit).await? {
            Ok(PinStanding::MissingCommit)
        } else if remotes && self.is_off_remote(commit) {
            Ok(PinStanding::OffRemote)
        } else {
            Ok(PinStanding::Settled)
        }
    }
}

pub async fn pin_standing(repo: &Repo, commit: &str, remotes: bool) -> Result<PinStanding, Error> {
    RemoteStanding::classify(repo, [commit], remotes)
        .await?
        .of(repo, commit, remotes)
        .await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Orphan {
    pub id: String,
    pub commit: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GcPlan {
    pub orphans: Vec<Orphan>,
    pub kept_elsewhere: usize,
}

struct Presence {
    here: HashSet<String>,
    elsewhere: HashSet<String>,
}

fn stems(names: Vec<String>) -> impl Iterator<Item = String> {
    names
        .into_iter()
        .filter(|name| is_entry_name(name))
        .map(|name| stem_of(&name).to_owned())
}

fn add_unique(list: &mut Vec<String>, sha: String) {
    if !list.contains(&sha) {
        list.push(sha);
    }
}

async fn tree_stems(repo: &Repo, revisions: Vec<String>) -> Result<HashSet<String>, Error> {
    let git = repo.git.clone();
    let rel = repo.rel.clone();
    let listed = map_concurrent(revisions, GIT_CONCURRENCY, move |revision| {
        let git = git.clone();
        let rel = rel.clone();
        async move { git.names_in_tree(&revision, &rel).await }
    })
    .await;
    let mut found = HashSet::new();
    for names in listed {
        found.extend(stems(names?));
    }
    Ok(found)
}

async fn presence(repo: &Repo) -> Result<Presence, Error> {
    let mut here: HashSet<String> = entry_ids_on_disk(&repo.dir).into_iter().collect();
    here.extend(stems(repo.git.names_in_index(&repo.rel).await?));
    here.extend(tree_stems(repo, vec!["HEAD".to_owned()]).await?);

    let mut elsewhere = HashSet::new();
    let mut revisions: Vec<String> = Vec::new();
    for tip in repo.git.branch_tips().await? {
        add_unique(&mut revisions, tip.sha);
    }
    for tip in repo.git.remote_tips().await? {
        add_unique(&mut revisions, tip.sha);
    }
    for worktree in repo.git.worktree_heads().await? {
        if worktree.path == repo.root() {
            continue;
        }
        add_unique(&mut revisions, worktree.head);
        if worktree.path.exists() {
            elsewhere.extend(entry_ids_on_disk(&worktree.path.join(&repo.rel)));
            let git = Git::new(worktree.path);
            elsewhere.extend(stems(git.names_in_index(&repo.rel).await?));
        }
    }
    for stash in repo.git.stash_commits().await? {
        for suffix in ["^2", "^3"] {
            if let Some(sha) = repo.git.commit_of(&format!("{stash}{suffix}")).await? {
                add_unique(&mut revisions, sha);
            }
        }
        add_unique(&mut revisions, stash);
    }
    elsewhere.extend(tree_stems(repo, revisions).await?);
    Ok(Presence { here, elsewhere })
}

pub async fn plan_gc_refs(repo: &Repo) -> Result<GcPlan, Error> {
    let found = presence(repo).await?;
    let mut orphans = Vec::new();
    let mut kept_elsewhere = 0;
    for pin in repo.git.pin_refs().await? {
        let Some(commit) = pin.commit else {
            continue;
        };
        if found.here.contains(&pin.id) {
            continue;
        }
        if found.elsewhere.contains(&pin.id) {
            kept_elsewhere += 1;
        } else {
            orphans.push(Orphan { id: pin.id, commit });
        }
    }
    Ok(GcPlan {
        orphans,
        kept_elsewhere,
    })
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
    Repointed,
    Unrepairable,
}

pub struct Repaired {
    pub id: String,
    pub commit: String,
    pub status: RepairStatus,
}

async fn restore_ref(
    repo: &Repo,
    id: &str,
    commit: &str,
    dry: bool,
    done: RepairStatus,
) -> Result<RepairStatus, Error> {
    if !is_full_commit(commit) || !repo.git.commit_exists(commit).await? {
        return Ok(RepairStatus::Unrepairable);
    }
    if !dry {
        pin_ref(repo, id, commit).await?;
    }
    Ok(done)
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
        let found = existing
            .iter()
            .find(|r| r.id == id && r.commit.as_deref() == Some(&commit));
        let status = match found {
            Some(r) if r.sha == commit => RepairStatus::Fine,
            Some(_) => restore_ref(repo, &id, &commit, dry, RepairStatus::Repointed).await?,
            None => restore_ref(repo, &id, &commit, dry, RepairStatus::Created).await?,
        };
        results.push(Repaired { id, commit, status });
    }
    for pin in &existing {
        let Some(commit) = &pin.commit else {
            continue;
        };
        let handled = results
            .iter()
            .any(|done| done.id == pin.id && &done.commit == commit);
        if pin.sha == *commit || handled {
            continue;
        }
        let status = restore_ref(repo, &pin.id, commit, dry, RepairStatus::Repointed).await?;
        results.push(Repaired {
            id: pin.id.clone(),
            commit: commit.clone(),
            status,
        });
    }
    Ok(results)
}
