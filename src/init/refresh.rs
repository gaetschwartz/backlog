use camino::Utf8Path;
use serde::Serialize;

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files;
use super::justfile::{self, Removal};
use super::skill::{self, ManagedText, SkillPolicy};
use super::{Feature, git_hook};
use crate::config::Install;
use crate::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    UpToDate,
    Update,
    LeftUntouched,
    Create,
    Remove,
}

#[derive(Clone, Debug)]
pub struct ManagedFile {
    pub feature: Feature,
    pub status: FileStatus,
    pub path: String,
    pub note: Option<String>,
    pub plan: FeaturePlan,
}

impl ManagedFile {
    fn from_plan(feature: Feature, path: String, plan: FeaturePlan) -> Self {
        let status = if plan.changes.is_empty() {
            FileStatus::UpToDate
        } else if plan
            .changes
            .iter()
            .any(|change| matches!(change, Change::Write { replaces: true, .. }))
        {
            FileStatus::Update
        } else {
            FileStatus::Create
        };
        Self {
            feature,
            status,
            path,
            note: None,
            plan,
        }
    }

    fn untouched(feature: Feature, path: String, note: String) -> Self {
        Self {
            feature,
            status: FileStatus::LeftUntouched,
            path,
            note: Some(note),
            plan: FeaturePlan::up_to_date(),
        }
    }

    pub fn apply(&self) -> Result<(), Error> {
        if matches!(
            self.status,
            FileStatus::Update | FileStatus::Create | FileStatus::Remove
        ) {
            self.plan
                .apply()
                .map_err(|source| Error::wrap("cannot refresh the managed file", source))?;
        }
        Ok(())
    }
}

fn shown(root: &Utf8Path, path: &Utf8Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .as_str()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

fn plan_skill_file(root: &Utf8Path, managed: ManagedText) -> Result<ManagedFile, Error> {
    let path = managed.rel.to_owned();
    match skill::plan_file(root, managed, SkillPolicy::default()) {
        Ok(plan) => Ok(ManagedFile::from_plan(Feature::Skill, path, plan)),
        Err(InitError::ForeignSkill { .. }) => Ok(ManagedFile::untouched(
            Feature::Skill,
            path,
            "not managed by backlog; `backlog init --force-skill` replaces it".to_owned(),
        )),
        Err(InitError::Linked { .. }) => Ok(ManagedFile::untouched(
            Feature::Skill,
            path,
            "a symlink; backlog does not write through it".to_owned(),
        )),
        Err(source) => Err(Error::wrap("cannot check the Claude Code skill", source)),
    }
}

/// The obsolete Justfile module, found by its files whatever the install record says.
pub fn plan_justfile_removal(
    root: &Utf8Path,
    backlog_rel: &str,
    any_module: bool,
) -> Result<Option<ManagedFile>, Error> {
    let removal = justfile::plan_removal(root, backlog_rel, any_module)
        .map_err(|source| Error::wrap("cannot check the justfile module", source))?;
    Ok(match removal {
        Removal::Absent => None,
        Removal::Foreign { module } => Some(ManagedFile::untouched(
            Feature::Justfile,
            shown(root, &module),
            "obsolete, but edited by hand; delete it and its `mod backlog` line yourself"
                .to_owned(),
        )),
        Removal::Remove { module, plan } => Some(ManagedFile {
            feature: Feature::Justfile,
            status: FileStatus::Remove,
            path: module,
            note: None,
            plan,
        }),
    })
}

async fn plan_git_hook(root: &Utf8Path, backlog_rel: &str) -> Result<ManagedFile, Error> {
    const LABEL: &str = "cannot check the git hook";
    let hooks = super::hooks_dir(root).await?;
    let hook = git_hook::hook_path(&hooks);
    let path = shown(root, &hook);
    if files::is_symlink(&hook) {
        return Ok(ManagedFile::untouched(
            Feature::GitHook,
            path,
            "a symlink; backlog does not write through it".to_owned(),
        ));
    }
    let existing =
        files::read_optional_lossy(&hook).map_err(|source| Error::wrap(LABEL, source))?;
    if existing
        .as_deref()
        .is_some_and(|text| !git_hook::is_managed(text))
    {
        return Ok(ManagedFile::untouched(
            Feature::GitHook,
            path,
            "not managed by backlog; `backlog init` chains it behind the backlog hook".to_owned(),
        ));
    }
    let plan =
        git_hook::plan(&hooks, backlog_rel, false).map_err(|source| Error::wrap(LABEL, source))?;
    Ok(ManagedFile::from_plan(Feature::GitHook, path, plan))
}

pub async fn plan(
    root: &Utf8Path,
    backlog_rel: &str,
    install: &Install,
) -> Result<Vec<ManagedFile>, Error> {
    let mut files = Vec::with_capacity(4);
    if install.skill {
        for managed in skill::FILES {
            files.push(plan_skill_file(root, managed)?);
        }
    }
    files.extend(plan_justfile_removal(root, backlog_rel, false)?);
    if install.git_hook {
        files.push(plan_git_hook(root, backlog_rel).await?);
    }
    Ok(files)
}
