use camino::{Utf8Path, Utf8PathBuf};

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files::{self, FileMode};
use super::stamp::{self, Freshness, Syntax};
use crate::version::Version;

pub const MARKER: &str = "# backlog managed pre-commit hook";
pub const LEGACY_MARKER: &str = "# backlog-nu managed pre-commit hook";
pub const HOOK_FILE: &str = "pre-commit";
pub const CHAINED_FILE: &str = "pre-commit.before-backlog";
pub const LEGACY_CHAINED_FILE: &str = "pre-commit.before-backlog-nu";

const SHIM: &str = include_str!("../../hooks/pre-commit-shim.sh");
const PLACEHOLDER_MARKER: &str = "@MARKER@";
const PLACEHOLDER_BACKLOG_REL: &str = "@BACKLOG_REL@";
const PLACEHOLDER_CHAINED: &str = "@CHAINED@";

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn render_shim(backlog_rel: &str) -> String {
    stamp::render(SHIM, Version::current())
        .replace(PLACEHOLDER_MARKER, MARKER)
        .replace(PLACEHOLDER_BACKLOG_REL, &shell_quote(backlog_rel))
        .replace(PLACEHOLDER_CHAINED, CHAINED_FILE)
}

fn is_ours(text: &str, replace_legacy: bool) -> bool {
    text.lines()
        .any(|line| line == MARKER || (replace_legacy && line == LEGACY_MARKER))
}

pub fn is_managed(text: &str) -> bool {
    is_ours(text, false)
}

pub fn freshness(existing: &str, backlog_rel: &str) -> Freshness {
    stamp::assess(
        existing,
        &render_shim(backlog_rel),
        Syntax::Hash,
        Version::current(),
    )
}

pub fn plan(
    hooks_dir: &Utf8Path,
    backlog_rel: &str,
    replace_legacy: bool,
) -> Result<FeaturePlan, InitError> {
    let hook = hooks_dir.join(HOOK_FILE);
    if files::is_symlink(&hook) {
        return Err(InitError::Linked { path: hook });
    }
    let chained = hooks_dir.join(CHAINED_FILE);
    let legacy_chained = hooks_dir.join(LEGACY_CHAINED_FILE);
    let text = render_shim(backlog_rel);
    let existing = files::read_optional_lossy(&hook)?;
    let mut changes = Vec::with_capacity(3);
    let mut chain_occupied = chained.symlink_metadata().is_ok();

    if replace_legacy && legacy_chained.symlink_metadata().is_ok() {
        if chain_occupied {
            return Err(InitError::ChainTaken { hook, chained });
        }
        changes.push(Change::rename(&legacy_chained, &chained));
        chain_occupied = true;
    }

    let mut hook_remains = existing.is_some();
    let up_to_date = match &existing {
        Some(current) if is_ours(current, replace_legacy) => {
            freshness(current, backlog_rel) == Freshness::Current
                && files::has_mode(&hook, FileMode::Executable)
        }
        Some(_) => {
            if chain_occupied {
                return Err(InitError::ChainTaken { hook, chained });
            }
            changes.push(Change::rename(&hook, &chained));
            hook_remains = false;
            false
        }
        None => false,
    };
    if !up_to_date {
        changes.push(Change::write(
            &hook,
            text,
            FileMode::Executable,
            hook_remains,
        ));
    }
    Ok(FeaturePlan::with_changes(changes))
}

pub fn hook_path(hooks_dir: &Utf8Path) -> Utf8PathBuf {
    hooks_dir.join(HOOK_FILE)
}
