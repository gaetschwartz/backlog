use crate::version::Version;

pub const PLACEHOLDER: &str = "@VERSION@";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Html,
    Hash,
}

impl Syntax {
    const fn prefix(self) -> &'static str {
        match self {
            Self::Html => "<!-- backlog-version: ",
            Self::Hash => "# backlog-version: ",
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Html => " -->",
            Self::Hash => "",
        }
    }

    fn value(self, line: &str) -> Option<&str> {
        line.strip_prefix(self.prefix())?
            .strip_suffix(self.suffix())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Current,
    Outdated,
    Newer(Version),
    Modified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn detect(text: &str) -> Self {
        if text.contains("\r\n") {
            Self::Crlf
        } else {
            Self::Lf
        }
    }

    pub fn apply(self, text: String) -> String {
        match self {
            Self::Lf => text,
            Self::Crlf => text.replace('\n', "\r\n"),
        }
    }
}

pub fn render(template: &str, version: Version) -> String {
    template
        .replace('\r', "")
        .replace(PLACEHOLDER, &version.to_string())
}

pub fn stamp_of(text: &str, syntax: Syntax) -> Option<Version> {
    text.lines()
        .find_map(|line| syntax.value(line))
        .and_then(Version::parse)
}

fn body(text: &str, syntax: Syntax) -> String {
    let mut dropped = false;
    text.replace('\r', "")
        .split('\n')
        .filter(|line| {
            let stamp = !dropped && syntax.value(line).is_some();
            dropped |= stamp;
            !stamp
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn assess(existing: &str, rendered: &str, syntax: Syntax, current: Version) -> Freshness {
    if body(existing, syntax) == body(rendered, syntax) {
        return Freshness::Current;
    }
    match stamp_of(existing, syntax) {
        Some(written) if written > current => Freshness::Newer(written),
        Some(written) if written == current => Freshness::Modified,
        Some(_) | None => Freshness::Outdated,
    }
}
