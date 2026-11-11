use camino::Utf8Path;

use super::change::{Change, FeaturePlan};
use super::files::{self, FileMode};
use crate::dir::{POINTER_FILE, lexical_normalize};
use crate::error::Error;

fn recorded_dir(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    table.get("dir")?.as_str().map(str::to_owned)
}

fn relative(root: &Utf8Path, dir: &Utf8Path) -> Option<String> {
    dir.strip_prefix(root)
        .ok()
        .map(|rel| rel.as_str().replace('\\', "/"))
}

fn read_existing(root: &Utf8Path) -> Result<Option<String>, Error> {
    files::read_optional(&root.join(POINTER_FILE))
        .map_err(|source| Error::wrap("cannot read the pointer file", source))
}

fn targets(recorded: &str, relative: &str) -> bool {
    lexical_normalize(Utf8Path::new(recorded)) == Utf8Path::new(relative)
}

/// Refuses a backlog directory that the existing pointer file would hide from discovery.
pub fn guard(root: &Utf8Path, dir: &Utf8Path) -> Result<(), Error> {
    let Some(wanted) = relative(root, dir) else {
        return Ok(());
    };
    let Some(recorded) = read_existing(root)?.as_deref().and_then(recorded_dir) else {
        return Ok(());
    };
    if targets(&recorded, &wanted) {
        return Ok(());
    }
    Err(Error::usage_with_help(
        format!(
            "{POINTER_FILE} already points to {recorded:?}, so a backlog in {wanted:?} would never be found"
        ),
        format!(
            "use --dir {recorded} to keep that backlog, or edit or delete {POINTER_FILE} first"
        ),
    ))
}

/// Plans the `.backlog.toml` pointer at the repository top level that makes the custom backlog directory `dir` discoverable.
pub fn plan(root: &Utf8Path, dir: &Utf8Path) -> Result<FeaturePlan, Error> {
    let relative = relative(root, dir)
        .ok_or_else(|| Error::usage(format!("{dir} is outside the repository at {root}")))?;
    let path = root.join(POINTER_FILE);
    let existing = read_existing(root)?;
    if existing
        .as_deref()
        .and_then(recorded_dir)
        .is_some_and(|recorded| targets(&recorded, &relative))
    {
        return Ok(FeaturePlan::up_to_date());
    }
    let contents = format!("dir = {}\n", toml::Value::String(relative.clone()));
    let change = Change::write(&path, contents, FileMode::Regular, existing.is_some());
    Ok(FeaturePlan::with_changes(vec![change]).with_detail(format!("dir = {relative}")))
}
