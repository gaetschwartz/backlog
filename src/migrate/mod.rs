mod config_chain;
mod entries;
#[cfg(feature = "legacy-migrate")]
pub mod legacy;
#[cfg(feature = "legacy-migrate")]
mod nuon;
#[cfg(feature = "legacy-migrate")]
mod rewire;

use std::process::ExitCode;

use camino::{Utf8Path, Utf8PathBuf};
use clap::Args;
use serde::Serialize;

use crate::config::{CONFIG_SCHEMA, Config};
use crate::dir::{
    CONFIG_FILE, DEFAULT_DIR_NAME, configured_dir_from_env, is_repository_root, locate_with,
};
use crate::error::Error;
use crate::init::refresh::{self, FileStatus, ManagedFile};
use crate::refs::{convert_flat_refs, legacy_refs};
use crate::repo::Repo;
use crate::store::write_atomic;
use crate::version::Version;

use entries::{EntryPlan, Skipped};

#[derive(Args)]
pub struct MigrateArgs {
    /// Print the plan and write nothing
    #[arg(long)]
    pub dry_run: bool,
    /// Print JSON
    #[arg(short = 'r', long)]
    pub raw: bool,
    /// Leave the managed skill, rule and git hook alone
    #[arg(long)]
    pub no_files: bool,
    /// Also delete the vendored backlog-nu directory recorded by the old installer
    #[cfg(feature = "legacy-migrate")]
    #[arg(long)]
    pub remove_vendored: bool,
}

#[derive(Serialize)]
struct ConfigReport {
    from: u32,
    to: u32,
    changes: Vec<String>,
}

#[derive(Serialize)]
struct EntriesReport {
    upgraded: Vec<String>,
    current: usize,
    skipped: Vec<Skipped>,
}

#[derive(Serialize)]
struct FileReport {
    feature: &'static str,
    status: FileStatus,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize)]
struct Report {
    dry_run: bool,
    config: Option<ConfigReport>,
    entries: EntriesReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Vec<FileReport>>,
    legacy_pin_refs: usize,
}

fn looks_like_backlog_dir(candidate: &Utf8Path) -> bool {
    if candidate.join(CONFIG_FILE).is_file() {
        return true;
    }
    #[cfg(feature = "legacy-migrate")]
    if candidate.join(legacy::OLD_CONFIG_FILE).is_file() {
        return true;
    }
    false
}

fn locate(cwd: &Utf8Path) -> Result<Option<Utf8PathBuf>, Error> {
    let found = locate_with(cwd, configured_dir_from_env().as_deref()).map_err(|source| {
        Error::wrap(
            format!("cannot use the pointer file {}", source.path()),
            source,
        )
    })?;
    if found.is_some() {
        return Ok(found);
    }
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join(DEFAULT_DIR_NAME);
        if looks_like_backlog_dir(&candidate) {
            return Ok(Some(candidate));
        }
        if is_repository_root(ancestor) {
            break;
        }
    }
    Ok(None)
}

fn current_dir() -> Result<Utf8PathBuf, Error> {
    let cwd = std::env::current_dir().map_err(|source| Error::Io {
        path: ".".into(),
        source,
    })?;
    Utf8PathBuf::from_path_buf(cwd).map_err(|p| {
        Error::usage(format!(
            "the current directory is not UTF-8: {}",
            p.display()
        ))
    })
}

struct Outcome {
    wrote: bool,
    skipped: usize,
}

async fn read_config(dir: &Utf8Path) -> Result<String, Error> {
    let path = dir.join(CONFIG_FILE);
    let text = tokio::fs::read_to_string(&path)
        .await
        .map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
    Config::parse(&text, path.as_str())?;
    Ok(text)
}

fn print_files(files: &[ManagedFile]) {
    for file in files {
        let label = file.feature.label();
        let path = &file.path;
        match (file.status, &file.note) {
            (FileStatus::UpToDate, _) => println!("{label}: up to date"),
            (FileStatus::Update, _) => println!("{label}: update {path}"),
            (FileStatus::Create, _) => {
                println!("{label}: create {path} (missing; `backlog init` would create it)")
            }
            (FileStatus::LeftUntouched | FileStatus::Modified, note) => println!(
                "{label}: left untouched {path} ({})",
                note.as_deref().unwrap_or_default()
            ),
        }
    }
}

fn print_plan(config: Option<&config_chain::Upgrade>, entries: &EntryPlan, legacy_refs: usize) {
    match config {
        Some(plan) if plan.from < CONFIG_SCHEMA => println!(
            "config: schema {} -> {CONFIG_SCHEMA} ({})",
            plan.from,
            plan.changes.join(", ")
        ),
        Some(plan) => println!("config: {}", plan.changes.join(", ")),
        None => println!("config: already on schema {CONFIG_SCHEMA}"),
    }
    println!(
        "entries: {} to upgrade, {} already current, {} skipped",
        entries.upgrade.len(),
        entries.current,
        entries.skipped.len()
    );
    for skipped in &entries.skipped {
        println!("  skipped {}: {}", skipped.file, skipped.reason);
    }
    if legacy_refs > 0 {
        println!("pin refs: {legacy_refs} legacy ref(s) to convert");
    }
}

async fn migrate_dir(
    dir: &Utf8Path,
    args: &MigrateArgs,
    after_legacy: bool,
) -> Result<Outcome, Error> {
    if after_legacy && args.dry_run && !dir.join(CONFIG_FILE).is_file() {
        return Ok(Outcome {
            wrote: false,
            skipped: 0,
        });
    }
    let repo = Repo::open(dir).await?;
    let original = read_config(dir).await?;
    let preview =
        config_chain::upgrade(&original, false, Version::current()).map_err(|message| {
            Error::ConfigInvalid {
                label: CONFIG_FILE.to_owned(),
                problems: vec![message],
            }
        })?;
    let target = Config::parse(
        preview.as_ref().map_or(original.as_str(), |p| &p.text),
        CONFIG_FILE,
    )?;
    let entry_plan = entries::plan(&repo, &target).await?;
    let files = match (&target.install, args.no_files) {
        (Some(install), false) => Some(refresh::plan(repo.root(), &repo.rel, install).await?),
        _ => None,
    };
    let stamped_write = files
        .iter()
        .flatten()
        .any(|file| file.is_stamped() && file.writes());
    let config = config_chain::upgrade(
        &original,
        !entry_plan.upgrade.is_empty() || stamped_write,
        Version::current(),
    )
    .map_err(|message| Error::ConfigInvalid {
        label: CONFIG_FILE.to_owned(),
        problems: vec![message],
    })?;
    let pending_refs = legacy_refs(&repo.git.pin_refs().await?).count();
    if !args.raw {
        print_plan(config.as_ref(), &entry_plan, pending_refs);
        print_files(files.as_deref().unwrap_or_default());
    }
    let mut report = Report {
        dry_run: args.dry_run,
        config: config.as_ref().map(|c| ConfigReport {
            from: c.from,
            to: CONFIG_SCHEMA,
            changes: c.changes.clone(),
        }),
        entries: EntriesReport {
            upgraded: entry_plan.upgrade.iter().map(|(s, _)| s.clone()).collect(),
            current: entry_plan.current,
            skipped: entry_plan.skipped.clone(),
        },
        files: files.as_ref().map(|files| {
            files
                .iter()
                .map(|file| FileReport {
                    feature: file.feature.key(),
                    status: file.status,
                    path: file.path.clone(),
                    note: file.note.clone(),
                })
                .collect()
        }),
        legacy_pin_refs: pending_refs,
    };
    let mut wrote = false;
    if !args.dry_run {
        if let Some(plan) = &config {
            Config::parse(&plan.text, CONFIG_FILE)?;
            write_atomic(&dir.join(CONFIG_FILE), &plan.text).await?;
            wrote = true;
        }
        let applied = entries::apply(&repo, &entry_plan, &target).await?;
        wrote |= !applied.upgraded.is_empty();
        report.entries.current += applied.already_current;
        report.entries.upgraded = applied.upgraded;
        report.entries.skipped.extend(applied.skipped);
        if pending_refs > 0 {
            wrote |= !convert_flat_refs(&repo).await?.is_empty();
        }
    }
    let mut refreshed = 0;
    if !args.dry_run {
        for file in files.iter().flatten() {
            file.apply()?;
            refreshed += usize::from(file.writes());
        }
    }
    let skipped = report.entries.skipped.len();
    if args.raw {
        let text =
            serde_json::to_string_pretty(&report).map_err(|source| Error::Json { source })?;
        println!("{text}");
    } else if args.dry_run {
        println!("dry run: nothing was written");
    } else if wrote {
        println!(
            "upgraded {}{}",
            crate::plural::entries(report.entries.upgraded.len()),
            if config.is_some() {
                " and the config"
            } else {
                ""
            }
        );
    }
    if !args.raw && !args.dry_run {
        if refreshed > 0 {
            println!("refreshed {refreshed} managed file(s)");
        } else if !wrote && skipped == 0 {
            println!("nothing to migrate: the backlog is already on schema {CONFIG_SCHEMA}");
        }
    }
    if skipped > 0 {
        eprintln!(
            "fix it with `backlog edit <id> --tags ...` or the field named above; `backlog edit <id> --adopt` only if you edited the file by hand and the user agrees"
        );
    }
    Ok(Outcome {
        wrote: wrote || refreshed > 0,
        skipped,
    })
}

pub async fn run(args: &MigrateArgs) -> Result<ExitCode, Error> {
    let cwd = current_dir()?;
    let Some(dir) = locate(&cwd)? else {
        return Err(crate::cli::no_backlog(cwd).await);
    };
    #[cfg(feature = "legacy-migrate")]
    let legacy_ran = if nuon::present(&dir) {
        nuon::run(&dir, args.dry_run, args.remove_vendored).await?;
        true
    } else {
        false
    };
    #[cfg(not(feature = "legacy-migrate"))]
    let legacy_ran = false;
    let outcome = migrate_dir(&dir, args, legacy_ran).await?;
    if !args.raw {
        if outcome.skipped > 0 {
            println!(
                "finished with {} skipped",
                crate::plural::entries(outcome.skipped)
            );
        } else if !args.dry_run && (outcome.wrote || legacy_ran) {
            println!("done; review with `git status` and commit the changes");
        }
    }
    Ok(if outcome.skipped > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
