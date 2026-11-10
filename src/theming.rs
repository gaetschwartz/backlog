use std::fmt::{self, Display};
use std::io::{IsTerminal, stderr, stdout};
use std::sync::OnceLock;

use clap::ValueEnum;
use clap::builder::Styles;
use clap::builder::styling::{Color, RgbColor, Style as ClapStyle};
use owo_colors::{OwoColorize, Style};

use crate::cli::Cli;

mod palette {
    pub const LAVENDER: u32 = 0xb4befe;
    pub const BLUE: u32 = 0x89b4fa;
    pub const TEAL: u32 = 0x94e2d5;
    pub const MAUVE: u32 = 0xcba6f7;
    pub const OVERLAY1: u32 = 0x7f849c;
    pub const RED: u32 = 0xf38ba8;
    pub const PEACH: u32 = 0xfab387;
    pub const YELLOW: u32 = 0xf9e2af;
    pub const GREEN: u32 = 0xa6e3a1;
    pub const SKY: u32 = 0x89dceb;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum ColorMode {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Output {
    color: bool,
    unicode: bool,
}

struct Resolved {
    stdout: Output,
    stderr: Output,
}

static RESOLVED: OnceLock<Resolved> = OnceLock::new();

fn resolved() -> &'static Resolved {
    RESOLVED.get_or_init(|| {
        let mode = Cli::global().map_or_else(ColorMode::default, |cli| cli.color);
        Resolved {
            stdout: detect(stdout().is_terminal(), mode),
            stderr: detect(stderr().is_terminal(), mode),
        }
    })
}

fn detect(is_terminal: bool, mode: ColorMode) -> Output {
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    let dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
    decide(mode, is_terminal, no_color, dumb)
}

fn decide(mode: ColorMode, is_terminal: bool, no_color: bool, dumb: bool) -> Output {
    let capable = is_terminal && !no_color && !dumb;
    Output {
        color: match mode {
            ColorMode::Always => true,
            ColorMode::Never => false,
            ColorMode::Auto => capable,
        },
        unicode: is_terminal && !dumb,
    }
}

fn output(stream: Stream) -> Output {
    match stream {
        Stream::Stdout => resolved().stdout,
        Stream::Stderr => resolved().stderr,
    }
}

pub fn color_enabled(stream: Stream) -> bool {
    output(stream).color
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Id,
    Path,
    Tag,
    Sha,
    Date,
    Muted,
    Urgent,
    High,
    Normal,
    Low,
    Success,
    Warning,
    Error,
    Help,
    Heading,
}

struct Look {
    hex: Option<u32>,
    bold: bool,
}

impl Role {
    const fn look(self) -> Look {
        let (hex, bold) = match self {
            Self::Id => (Some(palette::LAVENDER), false),
            Self::Path => (Some(palette::BLUE), false),
            Self::Tag => (Some(palette::TEAL), false),
            Self::Sha => (Some(palette::MAUVE), false),
            Self::Date | Self::Muted | Self::Low => (Some(palette::OVERLAY1), false),
            Self::Urgent | Self::Error => (Some(palette::RED), true),
            Self::High => (Some(palette::PEACH), false),
            Self::Normal | Self::Warning => (Some(palette::YELLOW), false),
            Self::Success => (Some(palette::GREEN), false),
            Self::Help => (Some(palette::SKY), false),
            Self::Heading => (None, true),
        };
        Look { hex, bold }
    }

    fn style(self) -> Style {
        let look = self.look();
        let style = match look.hex {
            Some(hex) => {
                let (r, g, b) = channels(hex);
                Style::new().truecolor(r, g, b)
            }
            None => Style::new(),
        };
        if look.bold { style.bold() } else { style }
    }

    fn clap_style(self) -> ClapStyle {
        let look = self.look();
        let style = ClapStyle::new().fg_color(look.hex.map(|hex| {
            let (r, g, b) = channels(hex);
            Color::Rgb(RgbColor(r, g, b))
        }));
        if look.bold { style.bold() } else { style }
    }
}

const fn channels(hex: u32) -> (u8, u8, u8) {
    ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub fn clap_styles() -> Styles {
    Styles::styled()
        .header(Role::Id.clap_style().bold())
        .usage(Role::Id.clap_style().bold())
        .literal(Role::Path.clap_style())
        .placeholder(Role::Tag.clap_style())
        .error(Role::Error.clap_style())
        .valid(Role::Success.clap_style())
        .invalid(Role::Warning.clap_style())
}

pub struct Painted<T> {
    text: T,
    role: Role,
    stream: Stream,
}

impl<T> Painted<T> {
    pub fn on_stderr(self) -> Self {
        self.on(Stream::Stderr)
    }

    pub fn on(mut self, stream: Stream) -> Self {
        self.stream = stream;
        self
    }
}

impl<T: Display> Display for Painted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if color_enabled(self.stream) {
            Display::fmt(&self.text.style(self.role.style()), f)
        } else {
            Display::fmt(&self.text, f)
        }
    }
}

pub trait Themed: Display + Sized {
    fn role(self, role: Role) -> Painted<Self> {
        Painted {
            text: self,
            role,
            stream: Stream::Stdout,
        }
    }
}

impl<T: Display> Themed for T {}

const fn priority_role(priority: i64) -> Role {
    match priority {
        ..=1 => Role::Urgent,
        2 => Role::High,
        3 => Role::Normal,
        4.. => Role::Low,
    }
}

pub fn priority(priority: i64) -> Painted<String> {
    format!("P{priority}").role(priority_role(priority))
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
            Self::Done => Role::Success,
            Self::Unchanged => Role::Muted,
            Self::Warn => Role::Warning,
            Self::Fail => Role::Error,
        }
    }
}

pub struct Marked {
    mark: Mark,
    stream: Stream,
}

impl Marked {
    pub fn on_stderr(mut self) -> Self {
        self.stream = Stream::Stderr;
        self
    }
}

impl Display for Marked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let glyph = self.mark.glyph(output(self.stream).unicode);
        Painted {
            text: glyph,
            role: self.mark.role(),
            stream: self.stream,
        }
        .fmt(f)
    }
}

pub const fn mark(mark: Mark) -> Marked {
    Marked {
        mark,
        stream: Stream::Stdout,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(mode: ColorMode, tty: bool, no_color: bool, dumb: bool) -> bool {
        decide(mode, tty, no_color, dumb).color
    }

    #[test]
    fn auto_colors_only_a_capable_terminal() {
        assert!(color(ColorMode::Auto, true, false, false));
        assert!(!color(ColorMode::Auto, false, false, false));
        assert!(!color(ColorMode::Auto, true, true, false));
        assert!(!color(ColorMode::Auto, true, false, true));
    }

    #[test]
    fn always_and_never_ignore_the_environment() {
        assert!(color(ColorMode::Always, false, true, true));
        assert!(!color(ColorMode::Never, true, false, false));
    }

    #[test]
    fn glyphs_follow_the_terminal_not_the_mode() {
        assert!(decide(ColorMode::Always, false, false, false).color);
        assert!(!decide(ColorMode::Always, false, false, false).unicode);
        assert!(decide(ColorMode::Never, true, false, false).unicode);
    }

    #[test]
    fn priority_bands_run_from_urgent_to_low() {
        let roles: Vec<Role> = (1..=5).map(priority_role).collect();
        assert_eq!(
            roles,
            [Role::Urgent, Role::High, Role::Normal, Role::Low, Role::Low]
        );
    }
}
