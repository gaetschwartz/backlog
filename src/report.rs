use std::error::Error as StdError;
use std::io::Write as _;

use crate::error::Error;
use crate::theming::{Role, Themed};

pub fn print(error: &Error) {
    let mut out = std::io::stderr().lock();
    let _ = writeln!(out, "{} {error}", "error:".role(Role::Error).on_stderr());
    let mut source = error.source();
    while let Some(cause) = source {
        let _ = writeln!(
            out,
            "  {} {cause}",
            "caused by:".role(Role::Muted).on_stderr()
        );
        source = cause.source();
    }
    for help in error.help() {
        for (index, line) in help.lines().enumerate() {
            let label = if index == 0 { "help:" } else { "     " };
            let _ = writeln!(out, "  {} {line}", label.role(Role::Help).on_stderr());
        }
    }
}
