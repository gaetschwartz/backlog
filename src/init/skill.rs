use camino::Utf8Path;

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files::{self, FileMode};
use super::stamp::{self, Freshness, LineEnding, Syntax};
use crate::version::Version;

pub const SKILL_DIR_REL: &str = ".claude/skills/backlog";
pub const SKILL_FILE: &str = "SKILL.md";
pub const MANAGED_MARKER: &str = "<!-- managed by backlog init -->";
pub const RESTORE_HINT: &str = "`backlog init --force-skill` restores it";

/// A file the skill feature installs: the on-demand skill and the always-loaded rule that points at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedText {
    pub rel: &'static str,
    pub template: &'static str,
}

impl ManagedText {
    pub fn render(&self) -> String {
        stamp::render(self.template, Version::current())
    }
}

pub const SKILL: ManagedText = ManagedText {
    rel: ".claude/skills/backlog/SKILL.md",
    template: include_str!("../../skills/backlog/SKILL.md"),
};

pub const RULE: ManagedText = ManagedText {
    rel: ".claude/rules/backlog.md",
    template: include_str!("../../rules/backlog.md"),
};

pub const FILES: [ManagedText; 2] = [SKILL, RULE];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillPolicy {
    pub replace_legacy_symlink: bool,
    pub force: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Missing,
    Foreign,
    Managed(Freshness),
}

fn classify(existing: Option<&str>, rendered: &str) -> FileState {
    match existing {
        None => FileState::Missing,
        Some(text) if !text.contains(MANAGED_MARKER) => FileState::Foreign,
        Some(text) => FileState::Managed(stamp::assess(
            text,
            rendered,
            Syntax::Html,
            Version::current(),
        )),
    }
}

pub fn state(root: &Utf8Path, managed: ManagedText) -> Result<FileState, InitError> {
    if managed == SKILL {
        let dir = root.join(SKILL_DIR_REL);
        if files::is_symlink(&dir) {
            return Err(InitError::Linked { path: dir });
        }
    }
    let file = root.join(managed.rel);
    if files::is_symlink(&file) {
        return Err(InitError::Linked { path: file });
    }
    let existing = files::read_optional(&file)?;
    Ok(classify(existing.as_deref(), &managed.render()))
}

pub fn left_note(freshness: Freshness) -> Option<String> {
    match freshness {
        Freshness::Newer(written) => Some(format!(
            "written by backlog {written}, newer than this binary"
        )),
        Freshness::Modified => Some(format!("locally modified; {RESTORE_HINT}")),
        Freshness::Current | Freshness::Outdated => None,
    }
}

pub fn plan_file(
    root: &Utf8Path,
    managed: ManagedText,
    policy: SkillPolicy,
) -> Result<FeaturePlan, InitError> {
    let file = root.join(managed.rel);
    let mut changes = Vec::with_capacity(2);
    let mut replaces = true;
    if managed == SKILL {
        let dir = root.join(SKILL_DIR_REL);
        if files::is_symlink(&dir) {
            if !policy.replace_legacy_symlink {
                return Err(InitError::Linked { path: dir });
            }
            changes.push(Change::RemoveLink { path: dir });
            replaces = false;
        }
    }
    if replaces && files::is_symlink(&file) {
        return Err(InitError::Linked { path: file });
    }
    let existing = if replaces {
        files::read_optional(&file)?
    } else {
        None
    };
    let rendered = managed.render();
    let ending = existing
        .as_deref()
        .map_or(LineEnding::Lf, LineEnding::detect);
    let mut detail = None;
    let write = match classify(existing.as_deref(), &rendered) {
        FileState::Missing | FileState::Managed(Freshness::Outdated) => true,
        FileState::Foreign if policy.force => true,
        FileState::Foreign => return Err(InitError::ForeignSkill { path: file }),
        FileState::Managed(Freshness::Current) => false,
        FileState::Managed(Freshness::Newer(_) | Freshness::Modified) if policy.force => true,
        FileState::Managed(freshness @ (Freshness::Newer(_) | Freshness::Modified)) => {
            detail =
                left_note(freshness).map(|note| format!("{} left untouched: {note}", managed.rel));
            false
        }
    };
    if write {
        changes.push(Change::write(
            &file,
            ending.apply(rendered),
            FileMode::Regular,
            existing.is_some(),
        ));
    }
    let plan = FeaturePlan::with_changes(changes);
    Ok(match detail {
        Some(detail) => plan.with_detail(detail),
        None => plan,
    })
}

pub fn plan(root: &Utf8Path, policy: SkillPolicy) -> Result<FeaturePlan, InitError> {
    let mut plan = FeaturePlan::up_to_date();
    for managed in FILES {
        plan.extend(plan_file(root, managed, policy)?);
    }
    Ok(plan)
}
