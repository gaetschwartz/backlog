use crate::entry::Location;
use crate::error::Error;
use crate::git::Git;

pub async fn resolve_location(
    git: &Git,
    rev: &str,
    label: &str,
    location: &Location,
) -> Result<Vec<String>, Error> {
    let spec = format!("{rev}:{}", location.path);
    let kind = git.run(&["cat-file", "-t", &spec]).await?;
    if !kind.success {
        return Ok(vec![format!("{}: not found at {label}", location.path)]);
    }
    let Some(start) = location.start else {
        return Ok(Vec::new());
    };
    if kind.stdout.trim() != "blob" {
        return Ok(vec![format!("{}: line numbers need a file", location.path)]);
    }
    let text = git.out(&["cat-file", "blob", &spec]).await?;
    let total = text.lines().count() as u64;
    let last = location.end.unwrap_or(start);
    if last > total {
        return Ok(vec![format!(
            "{}: the file has only {total} lines at {label}",
            location.display()
        )]);
    }
    Ok(Vec::new())
}

pub async fn check_new_location(git: &Git, location: &Location) -> Result<Vec<String>, Error> {
    let found = resolve_location(git, "HEAD", "HEAD", location).await?;
    if !found.is_empty() || location.start.is_none() {
        return Ok(found);
    }
    let dirty = git
        .out(&["status", "--porcelain", "--", &location.path])
        .await?;
    if dirty.trim().is_empty() {
        Ok(Vec::new())
    } else {
        Ok(vec![format!(
            "{}: has uncommitted changes, so its line numbers may not match HEAD; commit first or cite the path without lines",
            location.path
        )])
    }
}
