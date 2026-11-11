use crate::entry::Location;
use crate::error::Error;
use crate::git::Git;
use crate::locate::hunk::{Hunk, parse_hunks};

pub async fn resolve_location(
    git: &Git,
    rev: &str,
    label: &str,
    location: &Location,
) -> Result<Vec<String>, Error> {
    let spec = format!("{rev}:{}", location.path);
    let Some(kind) = git.object_type(&spec).await? else {
        return Ok(vec![format!("{}: not found at {label}", location.path)]);
    };
    let Some(start) = location.start else {
        return Ok(Vec::new());
    };
    if kind != "blob" {
        return Ok(vec![format!("{}: line numbers need a file", location.path)]);
    }
    let text = git.blob_at(&spec).await?;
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

/// Locations as stored (line numbers at HEAD), plus a note for each one whose numbers moved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mapped {
    pub locations: Vec<Location>,
    pub notes: Vec<String>,
}

fn uncommitted_lines(location: &Location) -> String {
    format!(
        "{}: these lines are uncommitted; commit first, cite the bare path, or cite unchanged lines",
        location.display()
    )
}

fn total_lines(text: &str) -> u64 {
    u64::try_from(text.lines().count()).unwrap_or(u64::MAX)
}

fn working_tree_total(hunks: &[Hunk], head_total: u64) -> Option<u64> {
    let added: u64 = hunks.iter().map(|hunk| hunk.new_len).sum();
    let removed: u64 = hunks.iter().map(|hunk| hunk.old_len).sum();
    head_total.checked_add(added)?.checked_sub(removed)
}

/// The HEAD range holding exactly the working-tree lines `start..=end`, or `None` when any of them was added or changed.
fn head_range(hunks: &[Hunk], start: u64, end: u64) -> Option<(u64, u64)> {
    let mut removed: u64 = 0;
    let mut added: u64 = 0;
    for hunk in hunks {
        if hunk.new_len == 0 {
            if hunk.new_start < start {
                removed = removed.saturating_add(hunk.old_len);
                continue;
            }
            if hunk.new_start < end {
                return None;
            }
            break;
        }
        let last = hunk.new_start.saturating_add(hunk.new_len - 1);
        if last < start {
            removed = removed.saturating_add(hunk.old_len);
            added = added.saturating_add(hunk.new_len);
            continue;
        }
        if hunk.new_start <= end {
            return None;
        }
        break;
    }
    let shift = |line: u64| line.checked_add(removed)?.checked_sub(added);
    Some((shift(start)?, shift(end)?))
}

fn shift_note(cited: &Location, stored: &Location) -> Option<String> {
    let (Some(from), Some(to)) = (cited.start, stored.start) else {
        return None;
    };
    if from == to {
        return None;
    }
    let at_head = match (stored.start, stored.end) {
        (Some(start), Some(end)) if start != end => format!("lines {start}-{end}"),
        (Some(start), Some(_) | None) => format!("line {start}"),
        (None, _) => return None,
    };
    Some(format!("location: {} ({at_head} at HEAD)", cited.display()))
}

async fn to_head(git: &Git, location: &Location) -> Result<Result<Location, String>, Error> {
    let spec = format!("HEAD:{}", location.path);
    let Some(kind) = git.object_type(&spec).await? else {
        return Ok(Err(format!("{}: not found at HEAD", location.path)));
    };
    let Some(start) = location.start else {
        return Ok(Ok(location.clone()));
    };
    if kind != "blob" {
        return Ok(Err(format!("{}: line numbers need a file", location.path)));
    }
    let end = location.end.unwrap_or(start);
    if end < start {
        return Ok(Ok(location.clone()));
    }
    let diff = git
        .out(&[
            "diff",
            "HEAD",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--",
            &location.path,
        ])
        .await?;
    let head_total = total_lines(&git.blob_at(&spec).await?);
    if diff.trim().is_empty() {
        return Ok(if end > head_total {
            Err(format!(
                "{}: the file has only {head_total} lines at HEAD",
                location.display()
            ))
        } else {
            Ok(location.clone())
        });
    }
    let hunks = parse_hunks(&diff);
    if hunks.is_empty() || !git.root().join(&location.path).exists() {
        return Ok(Err(uncommitted_lines(location)));
    }
    let Some(total) = working_tree_total(&hunks, head_total) else {
        return Ok(Err(uncommitted_lines(location)));
    };
    if end > total {
        return Ok(Err(format!(
            "{}: the file has only {total} lines in the working tree",
            location.display()
        )));
    }
    Ok(match head_range(&hunks, start, end) {
        Some((head_start, head_end)) => Ok(Location {
            path: location.path.clone(),
            start: Some(head_start),
            end: location.end.map(|_| head_end),
        }),
        None => Err(uncommitted_lines(location)),
    })
}

/// Turns the cited line numbers of working-tree files into HEAD line numbers, collecting every problem.
pub async fn map_to_head(
    git: &Git,
    cited: &[Location],
) -> Result<Result<Mapped, Vec<String>>, Error> {
    let mut mapped = Mapped::default();
    let mut problems = Vec::new();
    for location in cited {
        match to_head(git, location).await? {
            Ok(stored) => {
                mapped.notes.extend(shift_note(location, &stored));
                mapped.locations.push(stored);
            }
            Err(problem) => problems.push(problem),
        }
    }
    Ok(if problems.is_empty() {
        Ok(mapped)
    } else {
        Err(problems)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunks(diff: &str) -> Vec<Hunk> {
        parse_hunks(diff)
    }

    #[test]
    fn lines_below_an_insertion_shift_up() {
        let hunks = hunks("@@ -0,0 +1,2 @@\n+a\n+b\n");
        assert_eq!(head_range(&hunks, 3, 4), Some((1, 2)));
    }

    #[test]
    fn lines_above_a_change_stay_put() {
        let hunks = hunks("@@ -10 +10,3 @@\n-x\n+a\n+b\n+c\n");
        assert_eq!(head_range(&hunks, 2, 9), Some((2, 9)));
    }

    #[test]
    fn lines_after_a_replacement_follow_the_length_difference() {
        let hunks = hunks("@@ -2,3 +2 @@\n-a\n-b\n-c\n+x\n");
        assert_eq!(head_range(&hunks, 3, 5), Some((5, 7)));
    }

    #[test]
    fn a_range_touching_changed_lines_is_refused() {
        let hunks = hunks("@@ -5 +5,2 @@\n-x\n+a\n+b\n");
        assert_eq!(head_range(&hunks, 4, 5), None);
        assert_eq!(head_range(&hunks, 6, 8), None);
        assert_eq!(head_range(&hunks, 1, 4), Some((1, 4)));
        assert_eq!(head_range(&hunks, 7, 8), Some((6, 7)));
    }

    #[test]
    fn a_range_spanning_a_deletion_is_refused_but_its_edges_are_not() {
        let hunks = hunks("@@ -4,2 +3,0 @@\n-a\n-b\n");
        assert_eq!(head_range(&hunks, 2, 3), Some((2, 3)));
        assert_eq!(head_range(&hunks, 3, 4), None);
        assert_eq!(head_range(&hunks, 4, 6), Some((6, 8)));
    }

    #[test]
    fn the_working_tree_length_follows_the_hunks() {
        let hunks = hunks("@@ -0,0 +1,2 @@\n+a\n+b\n@@ -9 +10,0 @@\n-x\n");
        assert_eq!(working_tree_total(&hunks, 20), Some(21));
    }
}
