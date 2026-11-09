use super::range::Fate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u64,
    pub old_len: u64,
    pub new_start: u64,
    pub new_len: u64,
}

fn parse_span(text: &str) -> Option<(u64, u64)> {
    match text.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

pub fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let (old_start, old_len) = parse_span(old)?;
    let (new_start, new_len) = parse_span(new)?;
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
    })
}

pub fn parse_hunks(diff: &str) -> Vec<Hunk> {
    diff.lines().filter_map(parse_hunk_header).collect()
}

pub fn shift_fates(hunks: &[Hunk], total: u64) -> Vec<Fate> {
    (1..=total)
        .map(|line| {
            let mut delta: i64 = 0;
            for hunk in hunks {
                let inside = hunk.old_len > 0
                    && line >= hunk.old_start
                    && line < hunk.old_start + hunk.old_len;
                if inside {
                    return Fate::Gone(None);
                }
                let before = if hunk.old_len == 0 {
                    line > hunk.old_start
                } else {
                    line >= hunk.old_start + hunk.old_len
                };
                if before {
                    delta += i64::try_from(hunk.new_len).unwrap_or(0)
                        - i64::try_from(hunk.old_len).unwrap_or(0);
                }
            }
            u64::try_from(i64::try_from(line).unwrap_or(0) + delta)
                .map_or(Fate::Gone(None), Fate::Survives)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_forms() {
        assert_eq!(
            parse_hunk_header("@@ -5,0 +6,2 @@ fn x()"),
            Some(Hunk {
                old_start: 5,
                old_len: 0,
                new_start: 6,
                new_len: 2
            })
        );
        assert_eq!(
            parse_hunk_header("@@ -20 +21,0 @@"),
            Some(Hunk {
                old_start: 20,
                old_len: 1,
                new_start: 21,
                new_len: 0
            })
        );
        assert_eq!(parse_hunk_header("+@@ nonsense"), None);
        assert_eq!(parse_hunk_header("@@ -x +1 @@"), None);
    }

    #[test]
    fn shifts_lines_around_hunks() {
        let hunks =
            parse_hunks("@@ -4,0 +5,2 @@\n+a\n+b\n@@ -20 +21,0 @@\n-gone\n@@ -30 +30 @@\n-x\n+y\n");
        let fates = shift_fates(&hunks, 32);
        assert_eq!(fates[3], Fate::Survives(4));
        assert_eq!(fates[4], Fate::Survives(7));
        assert_eq!(fates[18], Fate::Survives(21));
        assert_eq!(fates[19], Fate::Gone(None));
        assert_eq!(fates[20], Fate::Survives(22));
        assert_eq!(fates[24], Fate::Survives(26));
        assert_eq!(fates[29], Fate::Gone(None));
        assert_eq!(fates[30], Fate::Survives(32));
    }
}
