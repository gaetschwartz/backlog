use camino::Utf8Path;
use serde::Serialize;

use super::change::{Change, FeaturePlan, SkipReason};
use super::error::InitError;
use super::files;
use super::skill::{self, SkillPolicy};
use super::{Feature, git_hook, justfile};
use crate::config::Install;
use crate::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    UpToDate,
    Update,
    LeftUntouched,
    Create,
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
        if self.status == FileStatus::Update || self.status == FileStatus::Create {
            self.plan
                .apply()
                .map_err(|source| Error::wrap("cannot refresh the managed file", source))?;
        }
        Ok(())
    }
}

fn shown(root: &Utf8Path, path: &Utf8Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string()
}

fn plan_skill(root: &Utf8Path) -> Result<ManagedFile, Error> {
    let path = format!("{}/{}", skill::SKILL_DIR_REL, skill::SKILL_FILE);
    match skill::plan(root, SkillPolicy::default()) {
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

fn plan_justfile(root: &Utf8Path, backlog_rel: &str) -> Result<ManagedFile, Error> {
    let path = justfile::module_path(backlog_rel);
    let plan = justfile::plan(root, backlog_rel, false)
        .map_err(|source| Error::wrap("cannot check the justfile module", source))?;
    if plan.skipped == Some(SkipReason::OtherBacklogModule) {
        return Ok(ManagedFile::untouched(
            Feature::Justfile,
            path,
            "the justfile already declares another `mod backlog`".to_owned(),
        ));
    }
    Ok(ManagedFile::from_plan(Feature::Justfile, path, plan))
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
    let mut files = Vec::with_capacity(3);
    if install.skill {
        files.push(plan_skill(root)?);
    }
    if install.justfile {
        files.push(plan_justfile(root, backlog_rel)?);
    }
    if install.git_hook {
        files.push(plan_git_hook(root, backlog_rel).await?);
    }
    Ok(files)
}
