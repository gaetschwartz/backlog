#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    Survives(u64),
    Gone(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolved {
    Unchanged { start: u64, end: u64 },
    Modified { start: u64, end: u64 },
    Deleted,
}

pub struct FileMap {
    pub fates: Vec<Fate>,
    pub new_total: u64,
}

impl FileMap {
    pub fn last_seen(&self, start: u64, end: u64) -> Option<&str> {
        let from = usize::try_from(start).ok()?.checked_sub(1)?;
        let to = usize::try_from(end).ok()?;
        self.fates
            .get(from..to)?
            .iter()
            .find_map(|fate| match fate {
                Fate::Gone(Some(sha)) => Some(sha.as_str()),
                Fate::Gone(None) | Fate::Survives(_) => None,
            })
    }
}

fn survivor(fate: &Fate) -> Option<u64> {
    match fate {
        Fate::Survives(line) => Some(*line),
        Fate::Gone(_) => None,
    }
}

pub fn resolve_range(map: &FileMap, start: u64, end: u64) -> Option<Resolved> {
    let lo = usize::try_from(start).ok()?.checked_sub(1)?;
    let hi = usize::try_from(end).ok()?.checked_sub(1)?;
    let inside = map.fates.get(lo..=hi)?;
    let kept: Vec<u64> = inside.iter().filter_map(survivor).collect();
    if let (Some(first), Some(last)) = (kept.first(), kept.last()) {
        let contiguous =
            kept.len() == inside.len() && kept.windows(2).all(|pair| pair[1] == pair[0] + 1);
        let low = kept.iter().min().copied().unwrap_or(*first);
        let high = kept.iter().max().copied().unwrap_or(*last);
        return Some(if contiguous {
            Resolved::Unchanged {
                start: *first,
                end: *last,
            }
        } else {
            Resolved::Modified {
                start: low,
                end: high,
            }
        });
    }
    if !map.fates.iter().any(|fate| survivor(fate).is_some()) {
        return Some(Resolved::Deleted);
    }
    let above = map.fates[..lo].iter().rev().find_map(survivor).unwrap_or(0);
    let below = map.fates[hi + 1..]
        .iter()
        .find_map(survivor)
        .unwrap_or(map.new_total + 1);
    Some(if below > above + 1 {
        Resolved::Modified {
            start: above + 1,
            end: below - 1,
        }
    } else {
        Resolved::Deleted
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(spec: &[Option<u64>], new_total: u64) -> FileMap {
        FileMap {
            fates: spec
                .iter()
                .map(|n| n.map_or(Fate::Gone(Some("c".to_owned())), Fate::Survives))
                .collect(),
            new_total,
        }
    }

    #[test]
    fn contiguous_survivors_are_unchanged() {
        let m = map(&[Some(3), Some(4), Some(5)], 5);
        assert_eq!(
            resolve_range(&m, 1, 3),
            Some(Resolved::Unchanged { start: 3, end: 5 })
        );
    }

    #[test]
    fn edited_middle_is_modified_over_the_surviving_span() {
        let m = map(&[Some(1), None, Some(3)], 3);
        assert_eq!(
            resolve_range(&m, 1, 3),
            Some(Resolved::Modified { start: 1, end: 3 })
        );
    }

    #[test]
    fn deleted_end_shrinks_the_range() {
        let m = map(&[Some(1), Some(2), None, None], 2);
        assert_eq!(
            resolve_range(&m, 1, 4),
            Some(Resolved::Modified { start: 1, end: 2 })
        );
    }

    #[test]
    fn replaced_line_is_modified_and_removed_line_is_deleted() {
        let replaced = map(&[Some(1), None, Some(3)], 3);
        assert_eq!(
            resolve_range(&replaced, 2, 2),
            Some(Resolved::Modified { start: 2, end: 2 })
        );
        let removed = map(&[Some(1), None, Some(2)], 2);
        assert_eq!(resolve_range(&removed, 2, 2), Some(Resolved::Deleted));
    }

    #[test]
    fn no_survivor_at_all_is_deleted() {
        let m = map(&[None, None], 4);
        assert_eq!(resolve_range(&m, 1, 2), Some(Resolved::Deleted));
    }

    #[test]
    fn edges_use_the_file_boundaries() {
        let m = map(&[Some(1), None], 1);
        assert_eq!(resolve_range(&m, 2, 2), Some(Resolved::Deleted));
        let grown = map(&[Some(1), None], 3);
        assert_eq!(
            resolve_range(&grown, 2, 2),
            Some(Resolved::Modified { start: 2, end: 3 })
        );
    }

    #[test]
    fn out_of_file_is_none() {
        let m = map(&[Some(1)], 1);
        assert_eq!(resolve_range(&m, 2, 3), None);
    }
}
