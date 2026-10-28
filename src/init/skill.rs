use camino::Utf8Path;

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files::{self, FileMode};

pub const SKILL_DIR_REL: &str = ".claude/skills/backlog";
pub const SKILL_FILE: &str = "SKILL.md";
pub const MANAGED_MARKER: &str = "<!-- managed by backlog init -->";
pub const SKILL_TEXT: &str = include_str!("../../skills/backlog/SKILL.md");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillPolicy {
    pub replace_legacy_symlink: bool,
    pub force: bool,
}

pub fn plan(root: &Utf8Path, policy: SkillPolicy) -> Result<FeaturePlan, InitError> {
    let dir = root.join(SKILL_DIR_REL);
    let file = dir.join(SKILL_FILE);
    let mut changes = Vec::with_capacity(2);
    let mut replaces = true;
    if files::is_symlink(&dir) {
        if !policy.replace_legacy_symlink {
            return Err(InitError::Linked { path: dir });
        }
        changes.push(Change::RemoveLink { path: dir });
        replaces = false;
    } else if files::is_symlink(&file) {
        return Err(InitError::Linked { path: file });
    }
    let existing = if replaces {
        files::read_optional(&file)?
    } else {
        None
    };
    match &existing {
        Some(current) if current == SKILL_TEXT => {}
        Some(current) if !policy.force && !current.contains(MANAGED_MARKER) => {
            return Err(InitError::ForeignSkill { path: file });
        }
        _ => changes.push(Change::write(
            &file,
            SKILL_TEXT.to_owned(),
            FileMode::Regular,
            existing.is_some(),
        )),
    }
    Ok(FeaturePlan::with_changes(changes))
}
