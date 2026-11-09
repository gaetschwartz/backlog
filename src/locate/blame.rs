use std::collections::HashMap;

use super::range::Fate;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    pub sha: String,
    pub line_there: u64,
    pub line_pinned: u64,
    pub filename: String,
}

fn is_sha(token: &str) -> bool {
    matches!(token.len(), 40 | 64) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_header(line: &str) -> Option<(String, u64, u64)> {
    let mut tokens = line.split_ascii_whitespace();
    let sha = tokens.next().filter(|t| is_sha(t))?;
    let there = tokens.next()?.parse().ok()?;
    let pinned = tokens.next()?.parse().ok()?;
    Some((sha.to_owned(), there, pinned))
}

pub fn parse_porcelain(text: &str) -> Vec<BlameLine> {
    let mut lines = Vec::new();
    let mut header: Option<(String, u64, u64)> = None;
    let mut filename = String::new();
    for line in text.lines() {
        if line.starts_with('\t') {
            if let Some((sha, line_there, line_pinned)) = header.take() {
                lines.push(BlameLine {
                    sha,
                    line_there,
                    line_pinned,
                    filename: std::mem::take(&mut filename),
                });
            }
        } else if let Some(name) = line.strip_prefix("filename ") {
            name.clone_into(&mut filename);
        } else if let Some(parsed) = parse_header(line) {
            header = Some(parsed);
        }
    }
    lines
}

pub struct Blamed {
    pub fates: Vec<Fate>,
    pub new_path: Option<String>,
    pub survivors: usize,
}

pub fn blamed_fates(lines: &[BlameLine], total: u64, head: &str, old_path: &str) -> Blamed {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for line in lines.iter().filter(|l| l.sha == head) {
        *counts.entry(line.filename.as_str()).or_default() += 1;
    }
    let dominant = if counts.contains_key(old_path) {
        Some(old_path)
    } else {
        counts
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(name, _)| *name)
    };
    let mut fates = vec![Fate::Gone(None); usize::try_from(total).unwrap_or(0)];
    let mut survivors = 0;
    for line in lines {
        let Some(slot) = usize::try_from(line.line_pinned)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| fates.get_mut(n))
        else {
            continue;
        };
        *slot = if line.sha == head {
            if Some(line.filename.as_str()) == dominant {
                survivors += 1;
                Fate::Survives(line.line_there)
            } else {
                Fate::Gone(None)
            }
        } else {
            Fate::Gone(Some(line.sha.clone()))
        };
    }
    Blamed {
        fates,
        new_path: dominant.map(str::to_owned),
        survivors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "1111111111111111111111111111111111111111";
    const OLD: &str = "2222222222222222222222222222222222222222";

    fn sample() -> String {
        format!(
            "{HEAD} 7 5 2\nauthor x\nsummary 3333333333333333333333333333333333333333 1 1\nfilename sub/b.txt\n\tline 5\n{HEAD} 8 6\nfilename sub/b.txt\n\tline 6\n{OLD} 22 20 1\nfilename a.txt\n\tline 20\n"
        )
    }

    #[test]
    fn parses_line_porcelain() {
        let lines = parse_porcelain(&sample());
        assert_eq!(
            lines
                .iter()
                .map(|l| (
                    l.sha.as_str(),
                    l.line_there,
                    l.line_pinned,
                    l.filename.as_str()
                ))
                .collect::<Vec<_>>(),
            vec![
                (HEAD, 7, 5, "sub/b.txt"),
                (HEAD, 8, 6, "sub/b.txt"),
                (OLD, 22, 20, "a.txt")
            ]
        );
    }

    #[test]
    fn builds_fates_with_the_dominant_path() {
        let lines = parse_porcelain(&sample());
        let blamed = blamed_fates(&lines, 6, HEAD, "a.txt");
        assert_eq!(blamed.new_path.as_deref(), Some("sub/b.txt"));
        assert_eq!(blamed.survivors, 2);
        assert_eq!(blamed.fates[4], Fate::Survives(7));
        assert_eq!(blamed.fates[5], Fate::Survives(8));
    }
}
