use serde::Serialize;

use crate::display::EntryLine;
use crate::entry::{EntryId, Location, entry_ref};
use crate::error::Error;
use crate::query::{date_time_part, entry_json, tags_label};
use crate::repo::Repo;
use crate::schema::Entry;
use crate::store::parse_entry;
use crate::theming::{self, Role, Themed};

pub const DEFAULT_CONTEXT: usize = 3;
const SHORT_SHA: usize = 8;
const SEAL_WARNING: &str = "WARNING: this file was changed outside backlog (seal mismatch); the content below is unverified";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RefSource {
    Pin,
    Commit,
    Head,
}

impl RefSource {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pin => "pin",
            Self::Commit => "commit",
            Self::Head => "head",
        }
    }
}

#[derive(Serialize)]
pub struct ResolvedRef {
    pub name: String,
    pub sha: String,
    pub source: RefSource,
    pub notice: Option<String>,
    pub ancestor: Option<bool>,
    pub behind: Option<u64>,
}

#[derive(Serialize)]
pub struct Line {
    pub n: usize,
    pub text: String,
    pub cited: bool,
}

#[derive(Serialize)]
pub struct ExpandedLocation {
    #[serde(flatten)]
    pub location: Location,
    pub changed_since: Option<bool>,
    pub notice: Option<String>,
    pub lines: Vec<Line>,
}

pub struct Expanded {
    pub entry: Entry,
    pub reference: ResolvedRef,
    pub locations: Vec<ExpandedLocation>,
    pub blocks: Vec<EntryId>,
    pub resolved_in_commit: Option<String>,
}

fn short(sha: &str) -> &str {
    sha.get(..SHORT_SHA).unwrap_or(sha)
}

pub async fn resolve_ref(repo: &Repo, entry: &Entry) -> Result<ResolvedRef, Error> {
    {
        let commit = entry.added_at_commit.as_str();
        let pin = entry_ref(entry.id.as_str(), commit);
        let pinned = repo
            .git
            .run(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{pin}^{{commit}}"),
            ])
            .await?;
        if pinned.success {
            return Ok(ResolvedRef {
                name: pin,
                sha: pinned.stdout.trim().to_owned(),
                source: RefSource::Pin,
                notice: None,
                ancestor: None,
                behind: None,
            });
        }
        let found = repo
            .git
            .run(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{commit}^{{commit}}"),
            ])
            .await?;
        if found.success {
            return Ok(ResolvedRef {
                name: commit.to_owned(),
                sha: found.stdout.trim().to_owned(),
                source: RefSource::Commit,
                notice: Some(format!("{pin} is missing; using added_at_commit")),
                ancestor: None,
                behind: None,
            });
        }
    }
    Ok(ResolvedRef {
        name: "HEAD".to_owned(),
        sha: repo.git.head_sha().await?,
        source: RefSource::Head,
        notice: Some(format!(
            "neither the pinned ref nor added_at_commit exists in this clone; the lines below are at HEAD and may differ from the cited ones; re-pin with backlog repin {id} or backlog edit {id} <locations>",
            id = entry.id
        )),
        ancestor: None,
        behind: None,
    })
}

async fn expand_location(
    repo: &Repo,
    reference: &ResolvedRef,
    location: &Location,
    before: usize,
    after: usize,
) -> Result<ExpandedLocation, Error> {
    let changed_since = match (reference.source, reference.behind) {
        (RefSource::Head, _) => None,
        (_, Some(0)) => Some(false),
        _ => Some(
            !repo
                .git
                .run(&[
                    "diff",
                    "--quiet",
                    &reference.sha,
                    "HEAD",
                    "--",
                    &location.path,
                ])
                .await?
                .success,
        ),
    };
    let mut expanded = ExpandedLocation {
        location: location.clone(),
        changed_since,
        notice: None,
        lines: Vec::new(),
    };
    let Some(start) = location.start else {
        return Ok(expanded);
    };
    let blob = repo
        .git
        .run(&[
            "cat-file",
            "blob",
            &format!("{}:{}", reference.sha, location.path),
        ])
        .await?;
    if !blob.success {
        expanded.notice = Some(format!(
            "{} does not exist at {}",
            location.path,
            short(&reference.sha)
        ));
        return Ok(expanded);
    }
    let all: Vec<&str> = blob.stdout.lines().collect();
    let total = all.len();
    let last = location.end.unwrap_or(start);
    let start_n = usize::try_from(start).unwrap_or(usize::MAX);
    let last_n = usize::try_from(last).unwrap_or(0);
    if start_n > total {
        expanded.notice = Some(format!(
            "the cited lines are beyond the end of the file ({total} lines)"
        ));
        return Ok(expanded);
    }
    let from = start_n.saturating_sub(before).max(1);
    let to = total.min(last_n.saturating_add(after));
    expanded.lines = (from..=to)
        .map(|n| Line {
            n,
            text: all[n - 1].to_owned(),
            cited: n >= start_n && n <= last_n,
        })
        .collect();
    Ok(expanded)
}

async fn resolved_in_commit(repo: &Repo, entry: &Entry) -> Result<Option<String>, Error> {
    let Some(resolution) = &entry.resolution else {
        return Ok(None);
    };
    let rel = repo.entry_rel(entry.id.as_str());
    let history = repo.git.out(&["log", "--format=%H", "--", &rel]).await?;
    let mut introduced = None;
    for sha in history.lines() {
        let spec = format!("{sha}:{rel}");
        if repo.git.object_type(&spec).await?.is_none() {
            break;
        }
        let text = repo.git.blob_at(&spec).await?;
        let same_resolution = parse_entry(&text)
            .ok()
            .and_then(|version| version.resolution)
            .is_some_and(|found| found.resolved == resolution.resolved);
        if !same_resolution {
            break;
        }
        introduced = Some(sha.to_owned());
    }
    Ok(introduced)
}

pub async fn expand_entry(
    repo: &Repo,
    entry: Entry,
    blocks: Vec<EntryId>,
    before: usize,
    after: usize,
) -> Result<Expanded, Error> {
    let mut reference = resolve_ref(repo, &entry).await?;
    if reference.source != RefSource::Head {
        let head = repo.git.head_sha().await?;
        let ancestor = reference.sha == head || repo.git.is_ancestor(&reference.sha, &head).await?;
        reference.ancestor = Some(ancestor);
        if ancestor {
            let count = repo
                .git
                .out(&["rev-list", "--count", &format!("{}..HEAD", reference.sha)])
                .await?;
            reference.behind = count.trim().parse().ok();
        }
    }
    let mut locations = Vec::with_capacity(entry.locations.len());
    for location in &entry.locations {
        locations.push(expand_location(repo, &reference, location, before, after).await?);
    }
    let resolved_in_commit = resolved_in_commit(repo, &entry).await?;
    Ok(Expanded {
        entry,
        reference,
        locations,
        blocks,
        resolved_in_commit,
    })
}

impl Expanded {
    pub fn to_json(&self) -> Result<serde_json::Value, Error> {
        let mut value = entry_json(&self.entry)?;
        let locations =
            serde_json::to_value(&self.locations).map_err(|source| Error::Json { source })?;
        let reference =
            serde_json::to_value(&self.reference).map_err(|source| Error::Json { source })?;
        if let Some(object) = value.as_object_mut() {
            object.insert("locations".to_owned(), locations);
            object.insert("ref".to_owned(), reference);
            object.insert(
                "blocks".to_owned(),
                serde_json::to_value(&self.blocks).map_err(|source| Error::Json { source })?,
            );
            object.insert(
                "resolved_in_commit".to_owned(),
                serde_json::to_value(&self.resolved_in_commit)
                    .map_err(|source| Error::Json { source })?,
            );
        }
        Ok(value)
    }

    pub fn render(&self) -> String {
        let entry = &self.entry;
        let sha = short(&self.reference.sha).role(Role::Sha);
        let provenance = match self.reference.source {
            RefSource::Head => format!("HEAD ({sha}), not the pinned commit"),
            RefSource::Pin | RefSource::Commit => format!(
                "{} ({sha}), {}",
                self.reference.name,
                standing(&self.reference)
            ),
        };
        let notice = "NOTICE:".role(Role::Warning);
        let mut lines: Vec<String> = Vec::new();
        if !entry.seal_valid() {
            lines.push(SEAL_WARNING.role(Role::Warning).to_string());
        }
        lines.push(EntryLine::new(&entry.id, entry.priority, &entry.note).to_string());
        lines.push(format!(
            "{}  {}  {}  {}",
            (&entry.id).role(Role::Id),
            theming::priority(entry.priority),
            tags_label(&entry.tags),
            date_time_part(entry.added).role(Role::Date)
        ));
        lines.push(format!("{} {provenance}", "ref:".role(Role::Muted)));
        if let Some(text) = &self.reference.notice {
            lines.push(format!("{notice} {text}"));
        }
        if !entry.blocked_by.is_empty() {
            lines.push(format!(
                "{} {}",
                "blocked by:".role(Role::Muted),
                join_ids(&entry.blocked_by)
            ));
        }
        if !self.blocks.is_empty() {
            lines.push(format!(
                "{} {}",
                "blocks:".role(Role::Muted),
                join_ids(&self.blocks)
            ));
        }
        if let Some(resolution) = &entry.resolution {
            let when = date_time_part(resolution.resolved).role(Role::Date);
            let label = "resolved:".role(Role::Success);
            lines.push(match &self.resolved_in_commit {
                Some(sha) => format!("{label} {when} in {}", short(sha).role(Role::Sha)),
                None => format!("{label} {when} (not committed yet)"),
            });
            if let Some(note) = &resolution.note {
                lines.push(format!("{} {note}", "resolution:".role(Role::Muted)));
            }
        }
        lines.push(String::new());
        lines.push(entry.note.clone());
        if self.locations.is_empty() {
            lines.push(String::new());
            lines.push(format!("{notice} legacy entry without locations"));
        }
        for location in &self.locations {
            lines.push(String::new());
            lines.push(render_location(location));
        }
        lines.join("\n")
    }
}

fn standing(reference: &ResolvedRef) -> String {
    match (reference.ancestor, reference.behind) {
        (Some(false), _) => "not an ancestor of HEAD".to_owned(),
        (_, Some(1)) => "1 commit behind HEAD".to_owned(),
        (_, behind) => format!("{} commits behind HEAD", behind.unwrap_or(0)),
    }
}

fn join_ids(ids: &[EntryId]) -> String {
    ids.iter()
        .map(|id| id.as_str().role(Role::Id).to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_location(expanded: &ExpandedLocation) -> String {
    let tag = match expanded.changed_since {
        Some(true) => format!(
            "  {}",
            "[file CHANGED since that commit]".role(Role::Warning)
        ),
        Some(false) => format!(
            "  {}",
            "[file unchanged since that commit]".role(Role::Muted)
        ),
        None => String::new(),
    };
    let mut out = format!("== {}{tag}", expanded.location.display().role(Role::Path));
    if let Some(notice) = &expanded.notice {
        out.push_str(&format!("\n  {} {notice}", "!".role(Role::Warning)));
    }
    let width = expanded.lines.last().map_or(1, |l| l.n.to_string().len());
    for line in &expanded.lines {
        let mark = if line.cited { '>' } else { ' ' };
        out.push_str(&format!("\n{mark} {:>width$} | {}", line.n, line.text));
    }
    out
}
