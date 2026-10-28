use std::error::Error as StdError;
use std::io::Write as _;

use anstyle::{AnsiColor, Style};

use crate::error::Error;

const ERROR_STYLE: Style = Style::new()
    .bold()
    .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)));
const HELP_STYLE: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Cyan)));
const DIM_STYLE: Style = Style::new().dimmed();

pub fn print(error: &Error) {
    let mut out = anstream::stderr().lock();
    let _ = writeln!(out, "{ERROR_STYLE}error:{ERROR_STYLE:#} {error}");
    let mut source = error.source();
    while let Some(cause) = source {
        let _ = writeln!(out, "  {DIM_STYLE}caused by:{DIM_STYLE:#} {cause}");
        source = cause.source();
    }
    for help in error.help() {
        for (index, line) in help.lines().enumerate() {
            let label = if index == 0 { "help:" } else { "     " };
            let _ = writeln!(out, "  {HELP_STYLE}{label}{HELP_STYLE:#} {line}");
        }
    }
}
