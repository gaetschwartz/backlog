use camino::Utf8Path;
use serde::Serialize;

use crate::config::Config;
use crate::error::Error;
use crate::lock::with_entry_lock;
use crate::repo::Repo;
use crate::schema::{self, Entry, LATEST};
use crate::store::{entry_ids_on_disk, entry_path, symlinked_files, write_entry};

#[derive(Clone, Debug, Serialize)]
pub struct Skipped {
    pub file: String,
    pub reason: String,
}

pub enum Fate {
    Current,
    Upgrade { entry: Box<Entry>, from: u32 },
    Skip(String),
    Newer(u32),
}

pub struct EntryPlan {
    pub upgrade: Vec<(String, u32)>,
    pub current: usize,
    pub skipped: Vec<Skipped>,
}

pub struct Applied {
    pub upgraded: Vec<String>,
    pub already_current: usize,
    pub skipped: Vec<Skipped>,
}

pub fn classify(stem: &str, text: &str, config: &Config) -> Fate {
    let found = match schema::peek_schema(text) {
        Ok(found) => found,
        Err(message) => return Fate::Skip(message),
    };
    if found > LATEST {
        return Fate::Newer(found);
    }
    match schema::parse(text) {
        Err(message) => Fate::Skip(message),
        Ok(parsed) if parsed.entry.id.as_str() != stem => Fate::Skip(format!(
            "id: {:?} does not match the file name",
            parsed.entry.id.as_str()
        )),
        Ok(parsed) if parsed.schema == LATEST => Fate::Current,
        Ok(parsed) if parsed.entry.seal_valid() => {
            let problems = parsed.entry.validate(&config.strict_validation(None, true));
            if problems.is_empty() {
                Fate::Upgrade {
                    entry: Box::new(parsed.entry),
                    from: parsed.schema,
                }
            } else {
                Fate::Skip(format!(
                    "invalid after the upgrade, so it is left untouched: {}; fix it with `backlog edit {stem}`, then migrate again",
                    problems.join("; ")
                ))
            }
        }
        Ok(parsed) => Fate::Skip(format!(
            "seal: does not match the schema {} content, so it was edited by hand or damaged and is not re-sealed",
            parsed.schema
        )),
    }
}

fn newer_error(file: &str, found: u32) -> Error {
    Error::usage_with_help(
        format!(
            "{file} is on schema {found}, newer than this backlog supports ({LATEST}); nothing was changed"
        ),
        "run `backlog self update`",
    )
}

async fn read(dir: &Utf8Path, stem: &str) -> Result<String, String> {
    let path = entry_path(dir, stem).map_err(|e| e.to_string())?;
    tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| e.to_string())
}

pub async fn plan(repo: &Repo, config: &Config) -> Result<EntryPlan, Error> {
    let symlinks = symlinked_files(&repo.dir);
    let mut plan = EntryPlan {
        upgrade: Vec::new(),
        current: 0,
        skipped: Vec::new(),
    };
    for stem in entry_ids_on_disk(&repo.dir) {
        let file = format!("{stem}.toml");
        if symlinks.contains(&file) {
            plan.skipped.push(Skipped {
                file,
                reason: "symlink: entries must be regular files, not links".to_owned(),
            });
            continue;
        }
        match read(&repo.dir, &stem).await {
            Err(reason) => plan.skipped.push(Skipped { file, reason }),
            Ok(text) => match classify(&stem, &text, config) {
                Fate::Current => plan.current += 1,
                Fate::Upgrade { from, .. } => plan.upgrade.push((stem, from)),
                Fate::Skip(reason) => plan.skipped.push(Skipped { file, reason }),
                Fate::Newer(found) => return Err(newer_error(&file, found)),
            },
        }
    }
    Ok(plan)
}

async fn upgrade_locked(
    repo: &Repo,
    stem: &str,
    config: &Config,
) -> Result<Result<bool, String>, Error> {
    let text = match read(&repo.dir, stem).await {
        Ok(text) => text,
        Err(reason) => return Ok(Err(reason)),
    };
    match classify(stem, &text, config) {
        Fate::Current => Ok(Ok(false)),
        Fate::Upgrade { entry, .. } => {
            write_entry(&repo.dir, &entry).await?;
            Ok(Ok(true))
        }
        Fate::Skip(reason) => Ok(Err(reason)),
        Fate::Newer(found) => Ok(Err(format!(
            "schema: {found} is newer than this backlog supports ({LATEST})"
        ))),
    }
}

pub async fn apply(repo: &Repo, plan: &EntryPlan, config: &Config) -> Result<Applied, Error> {
    let mut applied = Applied {
        upgraded: Vec::new(),
        already_current: 0,
        skipped: Vec::new(),
    };
    for (stem, _) in &plan.upgrade {
        match with_entry_lock(repo, stem, upgrade_locked(repo, stem, config)).await? {
            Ok(true) => applied.upgraded.push(stem.clone()),
            Ok(false) => applied.already_current += 1,
            Err(reason) => applied.skipped.push(Skipped {
                file: format!("{stem}.toml"),
                reason,
            }),
        }
    }
    Ok(applied)
}
