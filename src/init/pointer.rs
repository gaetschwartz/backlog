use camino::Utf8Path;

use super::change::{Change, FeaturePlan};
use super::files::{self, FileMode};
use crate::dir::{POINTER_FILE, lexical_normalize};
use crate::error::Error;

fn recorded_dir(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    table.get("dir")?.as_str().map(str::to_owned)
}

/// Plans the `.backlog.toml` pointer at the repository top level that makes the custom backlog directory `dir` discoverable.
pub fn plan(root: &Utf8Path, dir: &Utf8Path) -> Result<FeaturePlan, Error> {
    let relative = dir
        .strip_prefix(root)
        .map(|rel| rel.as_str().replace('\\', "/"))
        .map_err(|_| Error::usage(format!("{dir} is outside the repository at {root}")))?;
    let path = root.join(POINTER_FILE);
    let existing = files::read_optional(&path)
        .map_err(|source| Error::wrap("cannot read the pointer file", source))?;
    if let Some(text) = &existing
        && recorded_dir(text).is_some_and(|recorded| {
            lexical_normalize(Utf8Path::new(&recorded)) == Utf8Path::new(&relative)
        })
    {
        return Ok(FeaturePlan::up_to_date());
    }
    let contents = format!("dir = {}\n", toml::Value::String(relative.clone()));
    let change = Change::write(&path, contents, FileMode::Regular, existing.is_some());
    Ok(FeaturePlan::with_changes(vec![change]).with_detail(format!("dir = {relative}")))
}
