use crate::entry::EntryId;

const SUMMARY_WIDTH: usize = 72;
const ELLIPSIS: char = '…';

fn summary(note: &str) -> String {
    let first = note
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if first.chars().count() <= SUMMARY_WIDTH {
        return first;
    }
    let taken: String = first.chars().take(SUMMARY_WIDTH - 1).collect();
    let mut cut = taken.trim_end().to_owned();
    cut.push(ELLIPSIS);
    cut
}

/// The one canonical way to name an entry for humans and agents: `` `<id>` (P<priority>) <summary> ``.
pub fn entry_line(id: &EntryId, priority: i64, note: &str) -> String {
    format!("`{id}` (P{priority}) {}", summary(note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(note: &str) -> String {
        entry_line(&EntryId::new("a1b2c3"), 2, note)
    }

    #[test]
    fn short_note() {
        assert_eq!(
            line("fingerprint ignores same-size edits that keep the mtime"),
            "`a1b2c3` (P2) fingerprint ignores same-size edits that keep the mtime"
        );
    }

    #[test]
    fn multi_line_note_keeps_the_first_line() {
        assert_eq!(
            line("first line\nsecond line\nthird"),
            "`a1b2c3` (P2) first line"
        );
    }

    #[test]
    fn crlf_note_keeps_the_first_line() {
        assert_eq!(line("first line\r\nsecond"), "`a1b2c3` (P2) first line");
    }

    #[test]
    fn whitespace_runs_collapse_and_trim() {
        assert_eq!(
            line("  spaced \t out   words  \nnext"),
            "`a1b2c3` (P2) spaced out words"
        );
    }

    #[test]
    fn empty_leading_lines_are_skipped() {
        assert_eq!(
            line("\n   \n\t\nreal summary\nmore"),
            "`a1b2c3` (P2) real summary"
        );
    }

    #[test]
    fn exactly_the_width_is_not_truncated() {
        let note = "x".repeat(SUMMARY_WIDTH);
        assert_eq!(line(&note), format!("`a1b2c3` (P2) {note}"));
    }

    #[test]
    fn long_note_is_truncated_to_the_width_with_an_ellipsis() {
        let note = "y".repeat(SUMMARY_WIDTH + 30);
        let expected = format!("`a1b2c3` (P2) {}…", "y".repeat(SUMMARY_WIDTH - 1));
        assert_eq!(line(&note), expected);
    }

    #[test]
    fn truncation_respects_multi_byte_characters() {
        let note = format!("{}é{}", "a".repeat(SUMMARY_WIDTH - 2), "tail".repeat(10));
        let expected = format!("`a1b2c3` (P2) {}é…", "a".repeat(SUMMARY_WIDTH - 2));
        assert_eq!(line(&note), expected);
        let wide = "日".repeat(SUMMARY_WIDTH + 5);
        let expected = format!("`a1b2c3` (P2) {}…", "日".repeat(SUMMARY_WIDTH - 1));
        assert_eq!(line(&wide), expected);
    }

    #[test]
    fn priority_is_rendered_as_given() {
        assert_eq!(entry_line(&EntryId::new("zz9"), 5, "n"), "`zz9` (P5) n");
    }

    #[test]
    fn a_cut_after_a_space_drops_the_space_before_the_ellipsis() {
        let note = format!("{} {}", "a".repeat(70), "b".repeat(10));
        assert_eq!(line(&note), format!("`a1b2c3` (P2) {}…", "a".repeat(70)));
    }
}
