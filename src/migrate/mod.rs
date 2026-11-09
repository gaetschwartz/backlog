pub mod legacy;
mod rewire;

use std::process::ExitCode;

use camino::{Utf8Path, Utf8PathBuf};
use clap::Args;

use crate::config::{Config, Install};
use crate::dir::{CONFIG_FILE, DEFAULT_DIR_NAME, backlog_dir, configured_dir_from_env};
use crate::entry::EntryId;
use crate::error::Error;
use crate::refs::{RepairStatus, convert_flat_refs, repair_refs};
use crate::repo::Repo;
use crate::schema::{Entry, Validation};
use crate::store::{entry_path, parse_entry, render_entry, write_atomic};
use crate::version::Version;
use crate::vocab::Vocabulary;

use legacy::{LegacyConfig, OLD_CONFIG_FILE, OLD_ENTRY_EXTENSION, convert_entry, parse_config};

#[derive(Args)]
pub struct MigrateArgs {
    /// Validate and print what would change; write nothing
    #[arg(long)]
    pub dry_run: bool,
    /// Also delete the vendored backlog-nu directory recorded by the old installer
    #[arg(long)]
    pub remove_vendored: bool,
}

struct Plan {
    config: Option<Config>,
    entries: Vec<(String, Entry)>,
    legacy_config: Option<LegacyConfig>,
}

fn locate(cwd: &Utf8Path) -> Utf8PathBuf {
    if let Some(configured) = configured_dir_from_env() {
        return backlog_dir(cwd, Some(&configured));
    }
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join(DEFAULT_DIR_NAME);
        if candidate.join(OLD_CONFIG_FILE).is_file() || candidate.join(CONFIG_FILE).is_file() {
            return candidate;
        }
    }
    cwd.join(DEFAULT_DIR_NAME)
}

fn old_entry_files(dir: &Utf8Path) -> Result<Vec<String>, Error> {
    let suffix = format!(".{OLD_ENTRY_EXTENSION}");
    let mut names: Vec<String> = dir
        .read_dir_utf8()
        .map_err(|source| Error::Io {
            path: dir.to_owned(),
            source,
        })?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_owned())
        .filter(|name| name.ends_with(&suffix) && name != OLD_CONFIG_FILE)
        .collect();
    names.sort();
    Ok(names)
}

fn refuse(problems: Vec<String>) -> Error {
    Error::Install {
        message: "the legacy backlog cannot be migrated; nothing was changed".to_owned(),
        help: Some(problems.join("\n")),
    }
}

async fn plan(dir: &Utf8Path) -> Result<Plan, Error> {
    let old_config_path = dir.join(OLD_CONFIG_FILE);
    let new_config_path = dir.join(CONFIG_FILE);
    let legacy_config = if old_config_path.is_file() {
        let text = tokio::fs::read_to_string(&old_config_path)
            .await
            .map_err(|source| Error::Io {
                path: old_config_path.clone(),
                source,
            })?;
        Some(
            parse_config(&text)
                .map_err(|message| refuse(vec![format!("{OLD_CONFIG_FILE}: {message}")]))?,
        )
    } else {
        None
    };
    let (vocabulary, tags_required): (Option<Vocabulary>, usize) =
        match (&legacy_config, new_config_path.is_file()) {
            (Some(legacy), _) => (
                Some(Vocabulary::from_names(
                    legacy.areas.iter().map(|area| area.to_lowercase()),
                )),
                1,
            ),
            (None, true) => {
                let existing = Config::load(dir).await?;
                (existing.tags, existing.tags_required)
            }
            (None, false) => {
                return Err(Error::MissingConfig {
                    path: old_config_path,
                });
            }
        };
    let config = if new_config_path.is_file() {
        None
    } else {
        legacy_config.as_ref().map(|legacy| {
            let mut config = Config::new(vocabulary.clone(), tags_required, Version::current());
            config.install = legacy.install.as_ref().map(|i| Install {
                git_hook: i.git_hook,
                claude_hook: i.claude_hook,
                skill: i.skill,
                justfile: i.justfile,
            });
            config
        })
    };
    let mut problems = Vec::new();
    let mut entries: Vec<(String, Entry)> = Vec::new();
    for name in old_entry_files(dir)? {
        let path = dir.join(&name);
        let stem = name
            .strip_suffix(&format!(".{OLD_ENTRY_EXTENSION}"))
            .unwrap_or(&name)
            .to_owned();
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            problems.push(format!(
                "{name}: symlink: entries must be regular files, not links"
            ));
            continue;
        }
        if !crate::entry::is_valid_id(&stem) {
            problems.push(format!("{name}: not an entry file"));
            continue;
        }
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(error) => {
                problems.push(format!("{name}: {error}"));
                continue;
            }
        };
        match convert_entry(&stem, &text, vocabulary.as_ref(), tags_required) {
            Ok(entry) => entries.push((stem, entry)),
            Err(found) => problems.extend(found.into_iter().map(|p| format!("{name}: {p}"))),
        }
    }
    let ids: Vec<EntryId> = entries.iter().map(|(_, e)| e.id.clone()).collect();
    for (stem, entry) in &entries {
        let options = Validation {
            vocabulary: vocabulary.as_ref(),
            tags_required,
            ids: Some(&ids),
            ignore_seal: false,
        };
        for problem in entry.validate(&options) {
            problems.push(format!("{stem}.nuon: {problem}"));
        }
        let target = entry_path(dir, stem)?;
        if let Ok(existing) = tokio::fs::read_to_string(&target).await {
            match parse_entry(&existing) {
                Ok(found) if found == *entry => {}
                _ => problems.push(format!(
                    "{stem}.toml already exists and differs from the converted {stem}.nuon"
                )),
            }
        }
    }
    if problems.is_empty() {
        Ok(Plan {
            config,
            entries,
            legacy_config,
        })
    } else {
        Err(refuse(problems))
    }
}

pub async fn run(args: &MigrateArgs) -> Result<ExitCode, Error> {
    let cwd = Utf8PathBuf::from_path_buf(std::env::current_dir().map_err(|source| Error::Io {
        path: ".".into(),
        source,
    })?)
    .map_err(|p| {
        Error::usage(format!(
            "the current directory is not UTF-8: {}",
            p.display()
        ))
    })?;
    let dir = locate(&cwd);
    let plan = plan(&dir).await?;
    let repo = Repo::open(&dir).await?;
    let verb = if args.dry_run {
        "would convert"
    } else {
        "converted"
    };
    if !args.dry_run {
        if let Some(config) = &plan.config {
            write_atomic(&dir.join(CONFIG_FILE), &config.render()?).await?;
        }
        for (stem, entry) in &plan.entries {
            write_atomic(&entry_path(&dir, stem)?, &render_entry(entry)?).await?;
        }
        for (stem, _) in &plan.entries {
            let old = dir.join(format!("{stem}.{OLD_ENTRY_EXTENSION}"));
            tokio::fs::remove_file(&old)
                .await
                .map_err(|source| Error::Io { path: old, source })?;
        }
        if plan.legacy_config.is_some() {
            let old = dir.join(OLD_CONFIG_FILE);
            tokio::fs::remove_file(&old)
                .await
                .map_err(|source| Error::Io { path: old, source })?;
        }
    }
    println!(
        "{verb} {} entries and the config in {dir}",
        plan.entries.len()
    );
    if args.dry_run {
        rewire::report_plan(&repo, plan.legacy_config.as_ref(), args.remove_vendored).await?;
        return Ok(ExitCode::SUCCESS);
    }
    let flat = convert_flat_refs(&repo).await?;
    if !flat.is_empty() {
        println!("converted {} legacy pin ref(s)", flat.len());
    }
    let repaired = repair_refs(&repo, false).await?;
    let created = repaired
        .iter()
        .filter(|r| r.status == RepairStatus::Created)
        .count();
    let unrepairable = repaired
        .iter()
        .filter(|r| r.status == RepairStatus::Unrepairable)
        .count();
    println!("pin refs: {created} created, {unrepairable} unrepairable");
    rewire::apply(&repo, plan.legacy_config.as_ref(), args.remove_vendored).await?;
    println!("done; review with `git status` and commit the changes");
    Ok(ExitCode::SUCCESS)
}
