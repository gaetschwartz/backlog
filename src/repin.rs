use std::collections::HashSet;

use crate::config::Config;
use crate::entry::{CommitSha, Location, SHORT_SHA};
use crate::error::Error;
use crate::git::BranchTip;
use crate::ids;
use crate::locate::{Status, locate_entry};
use crate::lock::with_entry_lock;
use crate::refs::{PinStanding, has_remote_branches, pin_ref, pin_standing};
use crate::repo::Repo;
use crate::resolve::resolve_location;
use crate::schema::Entry;
use crate::store::{find_entry, read_files, write_entry};

const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";

fn short(sha: &str) -> &str {
    sha.get(..SHORT_SHA).unwrap_or(sha)
}

pub struct Pin {
    pub sha: String,
    pub off_remote: bool,
}

impl Pin {
    pub fn announce(&self) {
        if self.off_remote {
            eprintln!("{}", off_remote_note(&self.sha));
        }
    }
}

fn off_remote_note(sha: &str) -> String {
    format!(
        "note: pinned to {}, which is not on any remote branch; run backlog repin after it is merged",
        short(sha)
    )
}

async fn remote_base(
    repo: &Repo,
    head: &str,
    remotes: &[BranchTip],
) -> Result<Option<String>, Error> {
    let mut candidates: Vec<String> = Vec::new();
    candidates.extend(repo.git.upstream_of_head().await?);
    candidates.extend(repo.git.symbolic_target(ORIGIN_HEAD).await?);
    candidates.extend(remotes.iter().map(|tip| tip.name.clone()));
    for candidate in candidates {
        let Some(tip) = repo.git.commit_of(&candidate).await? else {
            continue;
        };
        if let Some(base) = repo.git.merge_base(head, &tip).await? {
            return Ok(Some(base));
        }
    }
    Ok(None)
}

async fn same_content(repo: &Repo, base: &str, locations: &[Location]) -> Result<bool, Error> {
    let mut seen = HashSet::new();
    for location in locations {
        if !seen.insert(location.path.as_str()) {
            continue;
        }
        let there = repo
            .git
            .object_id(&format!("{base}:{}", location.path))
            .await?;
        let here = repo
            .git
            .object_id(&format!("HEAD:{}", location.path))
            .await?;
        if there.is_none() || there != here {
            return Ok(false);
        }
    }
    Ok(true)
}

pub async fn choose_pin(repo: &Repo, locations: &[Location]) -> Result<Pin, Error> {
    let head = repo.git.head_sha().await?;
    let remotes = repo.git.remote_tips().await?;
    if remotes.is_empty() || repo.git.on_remote_branch(&head).await? {
        return Ok(Pin {
            sha: head,
            off_remote: false,
        });
    }
    if let Some(base) = remote_base(repo, &head, &remotes).await?
        && same_content(repo, &base, locations).await?
    {
        return Ok(Pin {
            sha: base,
            off_remote: false,
        });
    }
    Ok(Pin {
        sha: head,
        off_remote: true,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Resolved,
    NoLocations,
    AlreadyPublished,
}

#[derive(Debug)]
pub enum Manual {
    MissingCommit { commit: String },
    Changed { lines: Vec<String> },
    Invalid { problems: Vec<String> },
}

#[derive(Debug)]
pub enum RepinOutcome {
    Repinned {
        from: String,
        to: String,
        moved: Vec<(Location, Location)>,
        off_remote: bool,
    },
    AlreadyThere,
    Skipped(Skip),
    Manual {
        locations: Vec<Location>,
        reason: Manual,
    },
}

pub struct RepinReport {
    pub id: String,
    pub result: Result<RepinOutcome, Error>,
}

impl RepinReport {
    pub fn needs_attention(&self) -> bool {
        matches!(self.result, Err(_) | Ok(RepinOutcome::Manual { .. }))
    }

    pub fn render(&self, dry: bool) -> Option<String> {
        let id = &self.id;
        let outcome = self.result.as_ref().ok()?;
        Some(match outcome {
            RepinOutcome::Repinned {
                from, to, moved, ..
            } => {
                let verb = if dry { "would repin" } else { "repinned" };
                let mut line = format!("{verb} {id} {} -> {}", short(from), short(to));
                for (old, new) in moved {
                    line.push_str(&format!(" ({} -> {})", old.display(), new.display()));
                }
                line
            }
            RepinOutcome::AlreadyThere => format!("{id}: already pinned there"),
            RepinOutcome::Skipped(Skip::Resolved) => format!("{id}: skipped, it is resolved"),
            RepinOutcome::Skipped(Skip::NoLocations) => {
                format!("{id}: skipped, it has no locations")
            }
            RepinOutcome::Skipped(Skip::AlreadyPublished) => {
                format!("{id}: skipped, its pin is already on a remote branch")
            }
            RepinOutcome::Manual { locations, reason } => {
                let edit = edit_command(id, locations);
                match reason {
                    Manual::MissingCommit { commit } => format!(
                        "{id}: needs a manual edit: pinned commit {} is not in this clone, so the cited lines cannot be checked; once you have checked them at HEAD, run: {edit}",
                        short(commit)
                    ),
                    Manual::Changed { lines } => format!(
                        "{id}: needs a manual edit: {}; update the locations, then run: {edit}",
                        lines.join("; ")
                    ),
                    Manual::Invalid { problems } => format!(
                        "{id}: needs a manual edit: {}; run: {edit}",
                        problems.join("; ")
                    ),
                }
            }
        })
    }
}

fn shell_word(text: &str) -> String {
    let plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_./:@%+=,-".contains(c));
    if plain {
        text.to_owned()
    } else {
        format!("\"{}\"", text.replace('"', "\\\""))
    }
}

fn edit_command(id: &str, locations: &[Location]) -> String {
    let mut command = format!("backlog edit {id}");
    for location in locations {
        command.push(' ');
        command.push_str(&shell_word(&location.display()));
    }
    command
}

async fn candidates(repo: &Repo) -> Result<Vec<String>, Error> {
    let remotes = has_remote_branches(repo).await?;
    let mut found = Vec::new();
    for file in read_files(&repo.dir).await {
        let Ok(entry) = file.outcome else {
            continue;
        };
        if entry.resolution.is_some()
            || entry.locations.is_empty()
            || !entry.added_at_commit.is_full()
        {
            continue;
        }
        let standing = pin_standing(repo, entry.added_at_commit.as_str(), remotes).await?;
        if standing != PinStanding::Settled {
            found.push(entry.id.to_string());
        }
    }
    Ok(found)
}

pub async fn repin_entries(
    repo: &Repo,
    inputs: &[String],
    dry: bool,
) -> Result<Vec<RepinReport>, Error> {
    let explicit = !inputs.is_empty();
    let targets = if explicit {
        ids::resolve_all(&repo.dir, inputs)?
    } else {
        candidates(repo).await?
    };
    let mut reports = Vec::with_capacity(targets.len());
    for id in targets {
        let result = with_entry_lock(repo, &id, repin_locked(repo, &id, dry, explicit)).await;
        reports.push(RepinReport { id, result });
    }
    Ok(reports)
}

async fn repin_locked(
    repo: &Repo,
    id: &str,
    dry: bool,
    explicit: bool,
) -> Result<RepinOutcome, Error> {
    let entry = find_entry(&repo.dir, id).await?;
    if !entry.seal_valid() {
        return Err(Error::SealMismatch { id: id.to_owned() });
    }
    if entry.resolution.is_some() {
        return Ok(RepinOutcome::Skipped(Skip::Resolved));
    }
    if entry.locations.is_empty() {
        return Ok(RepinOutcome::Skipped(Skip::NoLocations));
    }
    let commit = entry.added_at_commit.as_str();
    let remotes = has_remote_branches(repo).await?;
    let standing = pin_standing(repo, commit, remotes).await?;
    let manual = |reason| RepinOutcome::Manual {
        locations: entry.locations.clone(),
        reason,
    };
    match standing {
        PinStanding::Settled if !explicit => {
            return Ok(RepinOutcome::Skipped(Skip::AlreadyPublished));
        }
        PinStanding::MissingCommit => {
            return Ok(manual(Manual::MissingCommit {
                commit: commit.to_owned(),
            }));
        }
        PinStanding::Settled | PinStanding::OffRemote => {}
    }
    let translation = locate_entry(repo, &entry).await?;
    let unmoved: Vec<String> = translation
        .locations
        .iter()
        .filter(|t| t.status != Status::Unchanged)
        .map(|t| t.render())
        .collect();
    if !unmoved.is_empty() {
        return Ok(manual(Manual::Changed { lines: unmoved }));
    }
    let locations: Vec<Location> = translation
        .locations
        .iter()
        .map(|t| t.new.clone().unwrap_or_else(|| t.old.clone()))
        .collect();
    let pin = choose_pin(repo, &locations).await?;
    let mut problems = Vec::new();
    for location in &locations {
        problems.extend(resolve_location(&repo.git, &pin.sha, short(&pin.sha), location).await?);
    }
    if !problems.is_empty() {
        return Ok(manual(Manual::Invalid { problems }));
    }
    if pin.sha == commit && locations == entry.locations {
        return Ok(RepinOutcome::AlreadyThere);
    }
    let moved: Vec<(Location, Location)> = entry
        .locations
        .iter()
        .zip(&locations)
        .filter(|(old, new)| old != new)
        .map(|(old, new)| (old.clone(), new.clone()))
        .collect();
    let outcome = RepinOutcome::Repinned {
        from: commit.to_owned(),
        to: pin.sha.clone(),
        moved,
        off_remote: pin.off_remote,
    };
    if !dry {
        write_repinned(repo, &entry, locations, &pin).await?;
    }
    Ok(outcome)
}

async fn write_repinned(
    repo: &Repo,
    entry: &Entry,
    locations: Vec<Location>,
    pin: &Pin,
) -> Result<(), Error> {
    let config = Config::load(&repo.dir).await?;
    let mut edited = entry.clone();
    edited.locations = locations;
    edited.added_at_commit = CommitSha::new(pin.sha.clone());
    let sealed = edited.sealed();
    let problems = sealed.validate(&config.validation(None, false));
    if !problems.is_empty() {
        return Err(Error::CannotReseal {
            id: sealed.id.to_string(),
            problems,
        });
    }
    pin_ref(repo, sealed.id.as_str(), &pin.sha).await?;
    write_entry(&repo.dir, &sealed).await?;
    Ok(())
}

pub fn off_remote_summary(reports: &[RepinReport]) -> Vec<String> {
    let mut shas: Vec<&str> = Vec::new();
    for report in reports {
        if let Ok(RepinOutcome::Repinned {
            to,
            off_remote: true,
            ..
        }) = &report.result
            && !shas.contains(&to.as_str())
        {
            shas.push(to);
        }
    }
    shas.into_iter().map(off_remote_note).collect()
}
