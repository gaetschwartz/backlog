use std::fmt::{self, Display};
use std::io::{IsTerminal, stderr, stdout};

use anstyle::{AnsiColor, Style as Ansi};

pub const ENV_NO_COLOR: &str = "NO_COLOR";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Ok,
    Warn,
    Error,
    Dim,
    Bold,
}

impl Role {
    const fn ansi(self) -> Ansi {
        match self {
            Self::Ok => Ansi::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Green))),
            Self::Warn => Ansi::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Yellow))),
            Self::Error => Ansi::new()
                .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)))
                .bold(),
            Self::Dim => Ansi::new().dimmed(),
            Self::Bold => Ansi::new().bold(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Done,
    Unchanged,
    Warn,
    Fail,
}

impl Mark {
    const fn glyph(self, unicode: bool) -> &'static str {
        match (self, unicode) {
            (Self::Done, true) => "✓",
            (Self::Done, false) => "ok",
            (Self::Unchanged, true) => "·",
            (Self::Unchanged, false) => "--",
            (Self::Warn, true) => "!",
            (Self::Warn, false) => "warn",
            (Self::Fail, true) => "✗",
            (Self::Fail, false) => "error",
        }
    }

    const fn role(self) -> Role {
        match self {
            Self::Done => Role::Ok,
            Self::Unchanged => Role::Dim,
            Self::Warn => Role::Warn,
            Self::Fail => Role::Error,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    color: bool,
    unicode: bool,
}

pub struct Painted<T> {
    text: T,
    ansi: Option<Ansi>,
}

impl<T: Display> Display for Painted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.ansi {
            Some(ansi) => write!(f, "{ansi}{}{ansi:#}", self.text),
            None => self.text.fmt(f),
        }
    }
}

fn no_color_requested() -> bool {
    std::env::var_os(ENV_NO_COLOR).is_some_and(|value| !value.is_empty())
}

impl Style {
    pub const fn plain() -> Self {
        Self {
            color: false,
            unicode: false,
        }
    }

    pub fn for_stdout() -> Self {
        let terminal = stdout().is_terminal();
        Self {
            color: terminal && !no_color_requested(),
            unicode: terminal,
        }
    }

    pub fn for_stderr() -> Self {
        let terminal = stderr().is_terminal();
        Self {
            color: terminal && !no_color_requested(),
            unicode: terminal,
        }
    }

    pub const fn uses_color(self) -> bool {
        self.color
    }

    pub fn paint<T: Display>(self, role: Role, text: T) -> Painted<T> {
        Painted {
            text,
            ansi: self.color.then(|| role.ansi()),
        }
    }

    pub fn ok<T: Display>(self, text: T) -> Painted<T> {
        self.paint(Role::Ok, text)
    }

    pub fn warn<T: Display>(self, text: T) -> Painted<T> {
        self.paint(Role::Warn, text)
    }

    pub fn error<T: Display>(self, text: T) -> Painted<T> {
        self.paint(Role::Error, text)
    }

    pub fn dim<T: Display>(self, text: T) -> Painted<T> {
        self.paint(Role::Dim, text)
    }

    pub fn bold<T: Display>(self, text: T) -> Painted<T> {
        self.paint(Role::Bold, text)
    }

    pub fn mark(self, mark: Mark) -> Painted<&'static str> {
        self.paint(mark.role(), mark.glyph(self.unicode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_style_emits_no_escape_sequences() {
        let style = Style::plain();
        assert_eq!(
            format!(
                "{}{}{}",
                style.ok("a"),
                style.bold("b"),
                style.mark(Mark::Done)
            ),
            "abok"
        );
    }

    #[test]
    fn colored_style_wraps_text_and_resets() {
        let style = Style {
            color: true,
            unicode: true,
        };
        let text = style.ok("x").to_string();
        assert!(text.starts_with("\u{1b}[") && text.ends_with("\u{1b}[0m") && text.contains('x'));
        assert!(style.mark(Mark::Done).to_string().contains('✓'));
    }
}
