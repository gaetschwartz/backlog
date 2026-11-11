use camino::Utf8Path;

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files::{self, FileMode};

pub const SKILL_DIR_REL: &str = ".claude/skills/backlog";
pub const SKILL_FILE: &str = "SKILL.md";
pub const MANAGED_MARKER: &str = "<!-- managed by backlog init -->";

/// A file the skill feature installs: the on-demand skill and the always-loaded rule that points at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedText {
    pub rel: &'static str,
    pub text: &'static str,
}

pub const SKILL: ManagedText = ManagedText {
    rel: ".claude/skills/backlog/SKILL.md",
    text: include_str!("../../skills/backlog/SKILL.md"),
};

pub const RULE: ManagedText = ManagedText {
    rel: ".claude/rules/backlog.md",
    text: include_str!("../../rules/backlog.md"),
};

pub const FILES: [ManagedText; 2] = [SKILL, RULE];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillPolicy {
    pub replace_legacy_symlink: bool,
    pub force: bool,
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
    match &existing {
        Some(current) if current == managed.text => {}
        Some(current) if !policy.force && !current.contains(MANAGED_MARKER) => {
            return Err(InitError::ForeignSkill { path: file });
        }
        _ => changes.push(Change::write(
            &file,
            managed.text.to_owned(),
            FileMode::Regular,
            existing.is_some(),
        )),
    }
    Ok(FeaturePlan::with_changes(changes))
}

pub fn plan(root: &Utf8Path, policy: SkillPolicy) -> Result<FeaturePlan, InitError> {
    let mut plan = FeaturePlan::up_to_date();
    for managed in FILES {
        plan.extend(plan_file(root, managed, policy)?);
    }
    Ok(plan)
}
