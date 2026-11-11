use crate::entry::Location;
use crate::schema::Entry;

const NOTE_PREVIEW_CHARS: usize = 60;
const MAX_OVERLAP_NOTES: usize = 3;

fn same_locations(left: &[Location], right: &[Location]) -> bool {
    left.iter().all(|location| right.contains(location))
        && right.iter().all(|location| left.contains(location))
}

/// The first open entry with this exact note (after trimming) citing exactly these locations.
pub fn find_duplicate<'a>(
    entries: &'a [Entry],
    note: &str,
    locations: &[Location],
) -> Option<&'a Entry> {
    entries.iter().find(|entry| {
        entry.resolution.is_none()
            && entry.note.trim() == note.trim()
            && same_locations(&entry.locations, locations)
    })
}

fn overlaps(left: &Location, right: &Location) -> bool {
    if left.path != right.path {
        return false;
    }
    match (left.start, right.start) {
        (Some(left_start), Some(right_start)) => {
            let left_end = left.end.unwrap_or(left_start);
            let right_end = right.end.unwrap_or(right_start);
            left_start <= right_end && right_start <= left_end
        }
        (Some(_), None) | (None, Some(_)) | (None, None) => true,
    }
}

fn preview(note: &str) -> String {
    note.lines()
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(NOTE_PREVIEW_CHARS)
        .collect()
}

/// One line per open entry citing a location that overlaps one of `locations`.
pub fn overlap_notes(entries: &[Entry], locations: &[Location]) -> Vec<String> {
    let mut lines: Vec<String> = entries
        .iter()
        .filter(|entry| entry.resolution.is_none())
        .filter_map(|entry| {
            let cited = entry
                .locations
                .iter()
                .find(|theirs| locations.iter().any(|ours| overlaps(ours, theirs)))?;
            Some(format!(
                "note: open entries already cite {}: {} (P{}) {}",
                cited.display(),
                entry.id,
                entry.priority,
                preview(&entry.note)
            ))
        })
        .collect();
    if lines.len() > MAX_OVERLAP_NOTES {
        let more = lines.len() - MAX_OVERLAP_NOTES;
        lines.truncate(MAX_OVERLAP_NOTES);
        lines.push(format!("note: and {more} more"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, start: Option<u64>, end: Option<u64>) -> Location {
        Location {
            path: path.to_owned(),
            start,
            end,
        }
    }

    #[test]
    fn ranges_overlap_when_they_share_a_line() {
        assert!(overlaps(
            &at("a.rs", Some(1), Some(3)),
            &at("a.rs", Some(3), None)
        ));
        assert!(!overlaps(
            &at("a.rs", Some(1), Some(2)),
            &at("a.rs", Some(3), Some(4))
        ));
    }

    #[test]
    fn a_whole_file_overlaps_any_range_of_it() {
        assert!(overlaps(
            &at("a.rs", None, None),
            &at("a.rs", Some(9), None)
        ));
        assert!(!overlaps(&at("a.rs", None, None), &at("b.rs", None, None)));
    }
}
