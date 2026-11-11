use std::collections::BTreeMap;
use std::fmt;

use crate::error::Error;
use crate::repo::Repo;
use crate::store::{entry_path, is_entry_name, stem_of};

pub const MARKERS_MESSAGE: &str = "unresolved merge conflict";
const MARKERS: [&str; 3] = ["<<<<<<<", "=======", ">>>>>>>"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    Content,
    RemovedAndEdited,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub id: String,
    pub path: String,
    pub kind: ConflictKind,
}

impl Conflict {
    /// The message without the `<id>.toml:` prefix, for findings that already name the file.
    pub fn detail(&self) -> String {
        match self.kind {
            ConflictKind::Content => format!(
                "{MARKERS_MESSAGE}; take one side with git checkout --ours|--theirs {}, git add it, then re-apply the other side's change with backlog edit {}",
                self.path, self.id
            ),
            ConflictKind::RemovedAndEdited => format!(
                "{} was removed on one side and edited on the other; keep it with git add {}, or drop it with backlog rm {} (it also stages the deletion)",
                self.id, self.path, self.id
            ),
        }
    }
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            ConflictKind::Content => write!(f, "{}.toml: {}", self.id, self.detail()),
            ConflictKind::RemovedAndEdited => f.write_str(&self.detail()),
        }
    }
}

/// Which conflicts a command turns away; `rm` is the way out of a removed-and-edited entry, so it only refuses content conflicts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Any,
    ContentOnly,
}

impl Refusal {
    const fn applies(self, kind: ConflictKind) -> bool {
        match (self, kind) {
            (Self::Any, ConflictKind::Content | ConflictKind::RemovedAndEdited)
            | (Self::ContentOnly, ConflictKind::Content) => true,
            (Self::ContentOnly, ConflictKind::RemovedAndEdited) => false,
        }
    }
}

pub fn has_markers(text: &str) -> bool {
    let mut wanted = MARKERS.iter();
    let mut next = wanted.next();
    for line in text.lines() {
        if next.is_some_and(|marker| line.starts_with(marker)) {
            next = wanted.next();
        }
        if next.is_none() {
            return true;
        }
    }
    false
}

pub fn report_skipped(ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let mut named: Vec<&str> = ids.iter().map(String::as_str).collect();
    named.sort_unstable();
    eprintln!(
        "skipped {} with an unresolved merge conflict: {}; run `backlog check`",
        crate::plural::entries(named.len()),
        named.join(", ")
    );
}

#[derive(Clone, Copy)]
enum Stage {
    Base,
    Ours,
    Theirs,
}

impl Stage {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "1" => Some(Self::Base),
            "2" => Some(Self::Ours),
            "3" => Some(Self::Theirs),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Sides {
    ours: bool,
    theirs: bool,
}

fn entry_id<'a>(rel: &str, path: &'a str) -> Option<&'a str> {
    let name = if rel.is_empty() {
        path
    } else {
        path.strip_prefix(rel)?.strip_prefix('/')?
    };
    is_entry_name(name).then(|| stem_of(name))
}

/// Entry files with unmerged index stages, from `git ls-files -u`.
pub async fn unmerged(repo: &Repo) -> Result<Vec<Conflict>, Error> {
    let text = repo
        .git
        .out(&["ls-files", "-u", "-z", "--", repo.scope()])
        .await?;
    let mut sides: BTreeMap<&str, Sides> = BTreeMap::new();
    for record in text.split('\0').filter(|record| !record.is_empty()) {
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        let Some(id) = entry_id(&repo.rel, path) else {
            continue;
        };
        let entry = sides.entry(id).or_default();
        match meta.split(' ').nth(2).and_then(Stage::parse) {
            Some(Stage::Ours) => entry.ours = true,
            Some(Stage::Theirs) => entry.theirs = true,
            Some(Stage::Base) | None => {}
        }
    }
    Ok(sides
        .into_iter()
        .map(|(id, sides)| Conflict {
            id: id.to_owned(),
            path: repo.entry_rel(id),
            kind: if sides.ours && sides.theirs {
                ConflictKind::Content
            } else {
                ConflictKind::RemovedAndEdited
            },
        })
        .collect())
}

/// Stages the deletion of a removed entry file whose index entries are unmerged; returns its path when it did.
pub async fn stage_deletion(repo: &Repo, id: &str) -> Result<Option<String>, Error> {
    let path = repo.entry_rel(id);
    let listed = repo.git.out(&["ls-files", "-u", "-z", "--", &path]).await?;
    if listed.is_empty() {
        return Ok(None);
    }
    repo.git
        .out(&["rm", "--cached", "-q", "--ignore-unmatch", "--", &path])
        .await?;
    Ok(Some(path))
}

/// `unmerged`, plus the entries in `marked` (ids whose files carry conflict markers).
pub async fn detect(repo: &Repo, marked: &[String]) -> Result<Vec<Conflict>, Error> {
    let mut found = unmerged(repo).await?;
    for id in marked {
        if !found.iter().any(|conflict| conflict.id == *id) {
            found.push(Conflict {
                id: id.clone(),
                path: repo.entry_rel(id),
                kind: ConflictKind::Content,
            });
        }
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(found)
}

async fn marked(repo: &Repo, id: &str) -> Result<Option<Conflict>, Error> {
    let path = entry_path(&repo.dir, id)?;
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(Error::Io { path, source }),
    };
    Ok(
        has_markers(&String::from_utf8_lossy(&bytes)).then(|| Conflict {
            id: id.to_owned(),
            path: repo.entry_rel(id),
            kind: ConflictKind::Content,
        }),
    )
}

/// Fails with the conflict message when one of `ids` is in a merge conflict that `refusal` covers.
pub async fn refuse(repo: &Repo, ids: &[String], refusal: Refusal) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let unmerged = unmerged(repo).await?;
    for id in ids {
        let found = match unmerged.iter().find(|conflict| conflict.id == *id) {
            Some(conflict) => Some(conflict.clone()),
            None => marked(repo, id).await?,
        };
        if let Some(conflict) = found.filter(|conflict| refusal.applies(conflict.kind)) {
            return Err(Error::MergeConflict { conflict });
        }
    }
    Ok(())
}
