use camino::Utf8Path;
use serde::Serialize;

use super::change::{Change, FeaturePlan};
use super::claude;
use super::error::InitError;
use super::files;
use super::skill::{self, FileState, ManagedText, SkillPolicy};
use super::stamp::Freshness;
use super::{Feature, git_hook};
use crate::config::Install;
use crate::error::Error;

const GIT_HOOK_RESTORE_HINT: &str = "`backlog init` restores it";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    UpToDate,
    Update,
    LeftUntouched,
    Modified,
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

    fn left(feature: Feature, status: FileStatus, path: String, note: String) -> Self {
        Self {
            feature,
            status,
            path,
            note: Some(note),
            plan: FeaturePlan::up_to_date(),
        }
    }

    fn untouched(feature: Feature, path: String, note: String) -> Self {
        Self::left(feature, FileStatus::LeftUntouched, path, note)
    }

    pub fn is_stamped(&self) -> bool {
        self.feature.is_stamped()
    }

    pub fn writes(&self) -> bool {
        matches!(self.status, FileStatus::Update | FileStatus::Create)
    }

    pub fn apply(&self) -> Result<(), Error> {
        if self.writes() {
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

fn linked_note() -> String {
    "a symlink; backlog does not write through it".to_owned()
}

fn plan_skill_file(root: &Utf8Path, managed: ManagedText) -> Result<ManagedFile, Error> {
    let path = managed.rel.to_owned();
    let label = "cannot check the Claude Code skill";
    match skill::state(root, managed) {
        Ok(FileState::Foreign) => Ok(ManagedFile::untouched(
            Feature::Skill,
            path,
            "not managed by backlog; `backlog init --force-skill` replaces it".to_owned(),
        )),
        Ok(FileState::Managed(Freshness::Current)) => Ok(ManagedFile::from_plan(
            Feature::Skill,
            path,
            FeaturePlan::up_to_date(),
        )),
        Ok(FileState::Managed(freshness @ Freshness::Newer(_))) => Ok(ManagedFile::untouched(
            Feature::Skill,
            path,
            skill::left_note(freshness).unwrap_or_default(),
        )),
        Ok(FileState::Managed(freshness @ Freshness::Modified)) => Ok(ManagedFile::left(
            Feature::Skill,
            FileStatus::Modified,
            path,
            skill::left_note(freshness).unwrap_or_default(),
        )),
        Ok(FileState::Missing | FileState::Managed(Freshness::Outdated)) => {
            let plan = skill::plan_file(root, managed, SkillPolicy::default())
                .map_err(|source| Error::wrap(label, source))?;
            Ok(ManagedFile::from_plan(Feature::Skill, path, plan))
        }
        Err(InitError::Linked { .. }) => {
            Ok(ManagedFile::untouched(Feature::Skill, path, linked_note()))
        }
        Err(
            source @ (InitError::ChainTaken { .. }
            | InitError::SettingsParse { .. }
            | InitError::SettingsNotObject { .. }
            | InitError::SettingsShape { .. }
            | InitError::SettingsWrite { .. }
            | InitError::ForeignSkill { .. }
            | InitError::ConfigEdit { .. }
            | InitError::NotInteractive { .. }
            | InitError::InputClosed
            | InitError::Io { .. }),
        ) => Err(Error::wrap(label, source)),
    }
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
            linked_note(),
        ));
    }
    let existing =
        files::read_optional_lossy(&hook).map_err(|source| Error::wrap(LABEL, source))?;
    if let Some(text) = existing.as_deref() {
        if !git_hook::is_managed(text) {
            return Ok(ManagedFile::untouched(
                Feature::GitHook,
                path,
                "not managed by backlog; `backlog init` chains it behind the backlog hook"
                    .to_owned(),
            ));
        }
        match git_hook::freshness(text, backlog_rel) {
            Freshness::Newer(written) => {
                return Ok(ManagedFile::untouched(
                    Feature::GitHook,
                    path,
                    format!("written by backlog {written}, newer than this binary"),
                ));
            }
            Freshness::Modified => {
                return Ok(ManagedFile::left(
                    Feature::GitHook,
                    FileStatus::Modified,
                    path,
                    format!("locally modified; {GIT_HOOK_RESTORE_HINT}"),
                ));
            }
            Freshness::Current | Freshness::Outdated => {}
        }
    }
    let plan =
        git_hook::plan(&hooks, backlog_rel, false).map_err(|source| Error::wrap(LABEL, source))?;
    Ok(ManagedFile::from_plan(Feature::GitHook, path, plan))
}

fn plan_claude_hook(root: &Utf8Path) -> Result<ManagedFile, Error> {
    let settings = root.join(claude::SETTINGS_REL);
    let path = claude::SETTINGS_REL.to_owned();
    match claude::plan(&settings, false) {
        Ok(plan) => Ok(ManagedFile::from_plan(Feature::ClaudeHook, path, plan)),
        Err(
            InitError::SettingsParse { .. }
            | InitError::SettingsNotObject { .. }
            | InitError::SettingsShape { .. },
        ) => Ok(ManagedFile::untouched(
            Feature::ClaudeHook,
            path,
            "not readable as Claude Code settings; fix it, then run `backlog init`".to_owned(),
        )),
        Err(
            source @ (InitError::Linked { .. }
            | InitError::ChainTaken { .. }
            | InitError::SettingsWrite { .. }
            | InitError::ForeignSkill { .. }
            | InitError::ConfigEdit { .. }
            | InitError::NotInteractive { .. }
            | InitError::InputClosed
            | InitError::Io { .. }),
        ) => Err(Error::wrap("cannot check the Claude Code hooks", source)),
    }
}

pub async fn plan(
    root: &Utf8Path,
    backlog_rel: &str,
    install: &Install,
) -> Result<Vec<ManagedFile>, Error> {
    let mut files = Vec::with_capacity(5);
    if install.skill {
        for managed in skill::FILES {
            files.push(plan_skill_file(root, managed)?);
        }
    }
    if install.git_hook {
        files.push(plan_git_hook(root, backlog_rel).await?);
    }
    if install.claude_hook {
        files.push(plan_claude_hook(root)?);
    }
    Ok(files)
}
