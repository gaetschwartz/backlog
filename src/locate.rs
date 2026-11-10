mod blame;
mod changes;
pub(crate) mod hunk;
mod range;

use std::collections::HashMap;
use std::rc::Rc;

use serde::Serialize;

use crate::entry::{Location, SHORT_SHA};
use crate::error::Error;
use crate::repo::Repo;
use crate::schema::Entry;
use crate::show::{RefSource, resolve_ref};
use crate::theming::{Role, Themed};

use blame::{blamed_fates, parse_porcelain};
use changes::{Changes, parse_name_status};
use hunk::{parse_hunks, shift_fates};
use range::{FileMap, Resolved, resolve_range};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Unchanged,
    Modified,
    Deleted,
    FileDeleted,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Translation {
    pub index: usize,
    pub old: Location,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub approximate: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct EntryTranslation {
    pub id: String,
    pub pinned: String,
    pub head: String,
    pub locations: Vec<Translation>,
}

fn describe(error: &Error) -> String {
    let mut message = error.to_string();
    for help in error.help() {
        message.push_str(": ");
        message.push_str(&help);
    }
    message
}

fn short(sha: &str) -> &str {
    sha.get(..SHORT_SHA).unwrap_or(sha)
}

impl Translation {
    pub fn render(&self) -> String {
        let old = self.old.display().role(Role::Path);
        let by = |verb: &str| {
            self.commit.as_deref().map_or(String::new(), |sha| {
                format!(" {verb} {}", short(sha).role(Role::Sha))
            })
        };
        let mut line = match (self.status, &self.new) {
            (Status::Unchanged, Some(new)) if *new == self.old => {
                format!("{old}  {}", "unchanged".role(Role::Muted))
            }
            (Status::Unchanged, Some(new)) => {
                let moved = if new.path == self.old.path {
                    String::new()
                } else {
                    format!(" {}", "(moved)".role(Role::Muted))
                };
                format!(
                    "{old}  {} -> {}{moved}",
                    "unchanged".role(Role::Muted),
                    new.display().role(Role::Path)
                )
            }
            (Status::Unchanged, None) => format!("{old}  {}", "unchanged".role(Role::Muted)),
            (Status::Modified, Some(new)) => format!(
                "{old}  {} -> {} (edited{}; the entry may be stale)",
                "modified".role(Role::Warning),
                new.display().role(Role::Path),
                by("in")
            ),
            (Status::Modified, None) => {
                format!(
                    "{old}  {} (the entry may be stale)",
                    "modified".role(Role::Warning)
                )
            }
            (Status::Deleted, _) => {
                format!("{old}  {}{}", "deleted".role(Role::Error), by("by"))
            }
            (Status::FileDeleted, Some(new)) => format!(
                "{old}  {}{} (lines survive in {})",
                "file-deleted".role(Role::Error),
                by("by"),
                (&new.path).role(Role::Path)
            ),
            (Status::FileDeleted, None) => {
                format!("{old}  {}{}", "file-deleted".role(Role::Error), by("by"))
            }
            (Status::Error, _) => format!(
                "{old}  {} {}",
                "error:".role(Role::Error),
                self.message.as_deref().unwrap_or("cannot be translated")
            ),
        };
        if self.approximate && self.status != Status::Error {
            line.push(' ');
            line.push_str(
                &"[approximate: the pinned commit is not an ancestor of HEAD]"
                    .role(Role::Muted)
                    .to_string(),
            );
        }
        line
    }
}

impl EntryTranslation {
    pub fn render_lines(&self) -> Vec<String> {
        self.locations.iter().map(Translation::render).collect()
    }

    pub fn has_errors(&self) -> bool {
        self.locations.iter().any(|t| t.status == Status::Error)
    }
}

struct Mapped {
    map: FileMap,
    new_path: Option<String>,
    plausible: bool,
    path_at_head: bool,
}

struct Locator<'a> {
    repo: &'a Repo,
    pinned: String,
    head: String,
    ancestor: bool,
    changes: Option<Rc<Changes>>,
    maps: HashMap<String, Rc<Mapped>>,
    after: HashMap<String, Option<String>>,
}

pub async fn locate_entry(repo: &Repo, entry: &Entry) -> Result<EntryTranslation, Error> {
    let reference = resolve_ref(repo, entry).await?;
    let id = entry.id.as_str();
    if reference.source == RefSource::Head {
        return Err(Error::usage_with_help(
            format!(
                "entry {id}: its pinned commit {} is not in this clone",
                entry.added_at_commit.short()
            ),
            format!("re-pin with backlog repin {id} or backlog edit {id} <locations>"),
        ));
    }
    let head = repo.git.head_sha().await?;
    let ancestor = reference.sha == head || repo.git.is_ancestor(&reference.sha, &head).await?;
    let mut locator = Locator {
        repo,
        pinned: reference.sha.clone(),
        head: head.clone(),
        ancestor,
        changes: None,
        maps: HashMap::new(),
        after: HashMap::new(),
    };
    let mut locations = Vec::with_capacity(entry.locations.len());
    for (index, location) in entry.locations.iter().enumerate() {
        locations.push(match locator.translate(index, location).await {
            Ok(translation) => translation,
            Err(error) => locator.failed(index, location, &error),
        });
    }
    Ok(EntryTranslation {
        id: id.to_owned(),
        pinned: reference.sha,
        head,
        locations,
    })
}

fn lines_in(text: &str) -> u64 {
    text.lines().count() as u64
}

impl Locator<'_> {
    fn result(
        &self,
        index: usize,
        old: &Location,
        status: Status,
        new: Option<Location>,
        commit: Option<String>,
    ) -> Translation {
        Translation {
            index,
            old: old.clone(),
            status,
            new,
            commit,
            message: None,
            approximate: !self.ancestor,
        }
    }

    fn failed(&self, index: usize, old: &Location, error: &Error) -> Translation {
        let mut translation = self.result(index, old, Status::Error, None, None);
        translation.message = Some(describe(error));
        translation
    }

    fn unchanged_here(&self, index: usize, old: &Location) -> Translation {
        self.result(index, old, Status::Unchanged, Some(old.clone()), None)
    }

    async fn translate(&mut self, index: usize, old: &Location) -> Result<Translation, Error> {
        let spec = format!("{}:{}", self.pinned, old.path);
        let Some(kind) = self.repo.git.object_type(&spec).await? else {
            return Err(Error::usage(format!(
                "{} does not exist at its pinned commit {}",
                old.path,
                short(&self.pinned)
            )));
        };
        if self.pinned == self.head {
            return Ok(self.unchanged_here(index, old));
        }
        match old.start {
            Some(start) => {
                if kind != "blob" {
                    return Err(Error::usage(format!(
                        "{}: line numbers need a file",
                        old.display()
                    )));
                }
                self.translate_lines(index, old, start).await
            }
            None => self.translate_path(index, old, &kind).await,
        }
    }

    async fn name_status(&mut self) -> Result<Rc<Changes>, Error> {
        if let Some(changes) = &self.changes {
            return Ok(Rc::clone(changes));
        }
        let text = self
            .repo
            .git
            .out(&[
                "diff",
                "-M",
                "--name-status",
                "-z",
                &self.pinned,
                &self.head,
            ])
            .await?;
        let changes = Rc::new(parse_name_status(&text));
        self.changes = Some(Rc::clone(&changes));
        Ok(changes)
    }

    async fn exists_at_head(&self, path: &str) -> Result<bool, Error> {
        Ok(self
            .repo
            .git
            .object_type(&format!("{}:{path}", self.head))
            .await?
            .is_some())
    }

    async fn removed_in(&self, path: &str) -> Result<Option<String>, Error> {
        let range = format!("{}..{}", self.pinned, self.head);
        let out = self
            .repo
            .git
            .out(&[
                "log",
                "--reverse",
                "--format=%H",
                "--diff-filter=D",
                &range,
                "--",
                path,
            ])
            .await?;
        Ok(out.lines().next().map(str::to_owned))
    }

    async fn child_toward_head(&mut self, last_seen: &str) -> Result<Option<String>, Error> {
        if let Some(found) = self.after.get(last_seen) {
            return Ok(found.clone());
        }
        let range = format!("{last_seen}..{}", self.head);
        let out = self
            .repo
            .git
            .out(&[
                "rev-list",
                "--ancestry-path",
                "--parents",
                "--reverse",
                &range,
            ])
            .await?;
        let found = out.lines().find_map(|line| {
            let mut shas = line.split_ascii_whitespace();
            let sha = shas.next()?;
            shas.any(|parent| parent == last_seen)
                .then(|| sha.to_owned())
        });
        self.after.insert(last_seen.to_owned(), found.clone());
        Ok(found)
    }

    async fn translate_path(
        &mut self,
        index: usize,
        old: &Location,
        kind: &str,
    ) -> Result<Translation, Error> {
        let changes = self.name_status().await?;
        if kind == "blob" {
            if let Some(to) = changes.renames.get(&old.path) {
                return Ok(self.result(index, old, Status::Unchanged, Some(path_only(to)), None));
            }
            if changes.deleted.contains(&old.path) || !self.exists_at_head(&old.path).await? {
                let commit = self.removed_in(&old.path).await?;
                return Ok(self.result(index, old, Status::FileDeleted, None, commit));
            }
            return Ok(self.unchanged_here(index, old));
        }
        if self.exists_at_head(&old.path).await? {
            return Ok(self.unchanged_here(index, old));
        }
        let listing = self
            .repo
            .git
            .out(&[
                "ls-tree",
                "-r",
                "-z",
                "--name-only",
                &self.pinned,
                "--",
                &old.path,
            ])
            .await?;
        let destinations: Option<Vec<&String>> = listing
            .split('\0')
            .filter(|file| !file.is_empty())
            .map(|file| changes.renames.get(file))
            .collect();
        if let Some(directory) = destinations.as_deref().and_then(common_directory) {
            return Ok(self.result(
                index,
                old,
                Status::Unchanged,
                Some(path_only(&directory)),
                None,
            ));
        }
        let commit = self.removed_in(&old.path).await?;
        Ok(self.result(index, old, Status::FileDeleted, None, commit))
    }

    async fn mapped(&mut self, path: &str) -> Result<Rc<Mapped>, Error> {
        if let Some(found) = self.maps.get(path) {
            return Ok(Rc::clone(found));
        }
        let text = self
            .repo
            .git
            .blob_at(&format!("{}:{path}", self.pinned))
            .await?;
        let total = lines_in(&text);
        let path_at_head = self.exists_at_head(path).await?;
        let mapped = if self.ancestor {
            self.blame_mapped(path, total, path_at_head).await?
        } else {
            self.diff_mapped(path, total).await?
        };
        let mapped = Rc::new(mapped);
        self.maps.insert(path.to_owned(), Rc::clone(&mapped));
        Ok(mapped)
    }

    async fn head_total(&self, path: &str) -> Result<u64, Error> {
        let text = self
            .repo
            .git
            .blob_at(&format!("{}:{path}", self.head))
            .await?;
        Ok(lines_in(&text))
    }

    async fn blame_mapped(
        &self,
        path: &str,
        total: u64,
        path_at_head: bool,
    ) -> Result<Mapped, Error> {
        let lines = if total == 0 {
            Vec::new()
        } else {
            let lines = format!("1,{total}");
            let range = format!("{}..{}", self.pinned, self.head);
            let out = self
                .repo
                .git
                .out(&[
                    "blame",
                    "--reverse",
                    "-M",
                    "-C",
                    "-w",
                    "--line-porcelain",
                    "-L",
                    &lines,
                    &range,
                    "--",
                    path,
                ])
                .await?;
            parse_porcelain(&out)
        };
        let blamed = blamed_fates(&lines, total, &self.head, path);
        let new_total = match &blamed.new_path {
            Some(new) => self.head_total(new).await?,
            None => 0,
        };
        let plausible = path_at_head || (blamed.survivors as u64) * 2 >= total;
        Ok(Mapped {
            map: FileMap {
                fates: blamed.fates,
                new_total,
            },
            new_path: blamed.new_path,
            plausible,
            path_at_head,
        })
    }

    async fn diff_mapped(&mut self, path: &str, total: u64) -> Result<Mapped, Error> {
        let changes = self.name_status().await?;
        let target = changes.renames.get(path).map_or(path, String::as_str);
        let gone = changes.deleted.contains(path) || !self.exists_at_head(target).await?;
        if gone {
            return Ok(Mapped {
                map: FileMap {
                    fates: vec![range::Fate::Gone(None); usize::try_from(total).unwrap_or(0)],
                    new_total: 0,
                },
                new_path: None,
                plausible: true,
                path_at_head: false,
            });
        }
        let mut args = vec![
            "diff",
            "-U0",
            "-M",
            "-w",
            "--no-color",
            "--no-ext-diff",
            &self.pinned,
            &self.head,
            "--",
            path,
        ];
        if target != path {
            args.push(target);
        }
        let diff = self.repo.git.out(&args).await?;
        let fates = shift_fates(&parse_hunks(&diff), total);
        Ok(Mapped {
            map: FileMap {
                fates,
                new_total: self.head_total(target).await?,
            },
            new_path: Some(target.to_owned()),
            plausible: true,
            path_at_head: target == path,
        })
    }

    async fn translate_lines(
        &mut self,
        index: usize,
        old: &Location,
        start: u64,
    ) -> Result<Translation, Error> {
        let end = old.end.unwrap_or(start);
        let mapped = self.mapped(&old.path).await?;
        let Some(resolved) = resolve_range(&mapped.map, start, end) else {
            return Err(Error::usage(format!(
                "the file has only {} lines at its pinned commit {}",
                mapped.map.fates.len(),
                short(&self.pinned)
            )));
        };
        let Some(new_path) = mapped.new_path.clone() else {
            return if mapped.path_at_head {
                self.gone_lines(index, old, &mapped, start, end).await
            } else {
                let commit = self.removed_in(&old.path).await?;
                Ok(self.result(index, old, Status::FileDeleted, None, commit))
            };
        };
        let located = |first: u64, last: u64| Location {
            path: new_path.clone(),
            start: Some(first),
            end: (old.end.is_some() || last > first).then_some(last),
        };
        if !mapped.plausible && !matches!(resolved, Resolved::Unchanged { .. }) {
            let commit = self.removed_in(&old.path).await?;
            return Ok(self.result(
                index,
                old,
                Status::FileDeleted,
                Some(path_only(&new_path)),
                commit,
            ));
        }
        match resolved {
            Resolved::Unchanged { start: s, end: e } => {
                Ok(self.result(index, old, Status::Unchanged, Some(located(s, e)), None))
            }
            Resolved::Modified { start: s, end: e } => {
                let commit = self.first_change(&mapped, start, end).await?;
                Ok(self.result(index, old, Status::Modified, Some(located(s, e)), commit))
            }
            Resolved::Deleted => self.gone_lines(index, old, &mapped, start, end).await,
        }
    }

    async fn gone_lines(
        &mut self,
        index: usize,
        old: &Location,
        mapped: &Mapped,
        start: u64,
        end: u64,
    ) -> Result<Translation, Error> {
        let commit = self.first_change(mapped, start, end).await?;
        Ok(self.result(index, old, Status::Deleted, None, commit))
    }

    async fn first_change(
        &mut self,
        mapped: &Mapped,
        start: u64,
        end: u64,
    ) -> Result<Option<String>, Error> {
        let Some(last_seen) = mapped.map.last_seen(start, end).map(str::to_owned) else {
            return Ok(None);
        };
        self.child_toward_head(&last_seen).await
    }
}

fn path_only(path: &str) -> Location {
    Location {
        path: path.to_owned(),
        start: None,
        end: None,
    }
}

fn common_directory(files: &[&String]) -> Option<String> {
    let mut common: Option<Vec<&str>> = None;
    for file in files {
        let parts: Vec<&str> = file.split('/').collect();
        let dirs = &parts[..parts.len() - 1];
        common = Some(match common {
            None => dirs.to_vec(),
            Some(previous) => previous
                .iter()
                .zip(dirs)
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| *a)
                .collect(),
        });
    }
    common
        .filter(|dirs| !dirs.is_empty())
        .map(|dirs| dirs.join("/"))
}
