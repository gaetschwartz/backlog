use std::io::{self, BufRead, IsTerminal, Write};

use super::error::InitError;
use crate::error::Error;

pub trait Prompter {
    fn text(&mut self, label: &str, default: &str) -> Result<String, InitError>;
    fn confirm(&mut self, label: &str, default: bool) -> Result<bool, InitError>;
}

pub struct LinePrompter<R, W> {
    input: R,
    output: W,
    interactive: bool,
}

impl LinePrompter<io::StdinLock<'static>, io::Stdout> {
    pub fn stdio() -> Self {
        let stdin = io::stdin();
        let interactive = stdin.is_terminal();
        Self {
            input: stdin.lock(),
            output: io::stdout(),
            interactive,
        }
    }
}

impl<R: BufRead, W: Write> LinePrompter<R, W> {
    pub const fn new(input: R, output: W, interactive: bool) -> Self {
        Self {
            input,
            output,
            interactive,
        }
    }

    fn read_answer(&mut self, prompt: &str, label: &str) -> Result<String, InitError> {
        if !self.interactive {
            return Err(InitError::NotInteractive {
                question: label.to_owned(),
            });
        }
        let io_error = |source| InitError::Io {
            path: camino::Utf8PathBuf::from("<terminal>"),
            source,
        };
        write!(self.output, "{prompt}")
            .and_then(|()| self.output.flush())
            .map_err(io_error)?;
        let mut line = String::new();
        if self.input.read_line(&mut line).map_err(io_error)? == 0 {
            return Err(InitError::InputClosed);
        }
        Ok(line.trim().to_owned())
    }
}

impl<R: BufRead, W: Write> Prompter for LinePrompter<R, W> {
    fn text(&mut self, label: &str, default: &str) -> Result<String, InitError> {
        let answer = self.read_answer(&format!("{label} [{default}]: "), label)?;
        Ok(if answer.is_empty() {
            default.to_owned()
        } else {
            answer
        })
    }

    fn confirm(&mut self, label: &str, default: bool) -> Result<bool, InitError> {
        let hint = if default { "Y/n" } else { "y/N" };
        loop {
            let answer = self.read_answer(&format!("{label} [{hint}]: "), label)?;
            match answer.to_lowercase().as_str() {
                "" => return Ok(default),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => {
                    let _ = writeln!(self.output, "answer y or n");
                }
            }
        }
    }
}

pub struct Asker<'a> {
    assume_defaults: bool,
    prompter: &'a mut dyn Prompter,
}

impl<'a> Asker<'a> {
    pub fn new(assume_defaults: bool, prompter: &'a mut dyn Prompter) -> Self {
        Self {
            assume_defaults,
            prompter,
        }
    }

    pub fn text(&mut self, label: &str, default: &str) -> Result<String, Error> {
        if self.assume_defaults {
            return Ok(default.to_owned());
        }
        self.prompter
            .text(label, default)
            .map_err(|source| Error::wrap(format!("cannot ask \"{label}\""), source))
    }

    pub fn confirm(&mut self, label: &str, default: bool) -> Result<bool, Error> {
        if self.assume_defaults {
            return Ok(default);
        }
        self.prompter
            .confirm(label, default)
            .map_err(|source| Error::wrap(format!("cannot ask \"{label}\""), source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompter(input: &str, interactive: bool) -> LinePrompter<&[u8], Vec<u8>> {
        LinePrompter::new(input.as_bytes(), Vec::new(), interactive)
    }

    #[test]
    fn empty_answers_take_the_defaults() {
        let mut prompter = prompter("\n\n", true);
        assert_eq!(
            prompter.text("areas", "general").ok().as_deref(),
            Some("general")
        );
        assert_eq!(prompter.confirm("hook", true).ok(), Some(true));
    }

    #[test]
    fn confirm_asks_again_after_an_unrecognised_answer() {
        let mut prompter = prompter("maybe\nno\n", true);
        assert_eq!(prompter.confirm("hook", true).ok(), Some(false));
    }

    #[test]
    fn a_question_without_a_terminal_is_an_error() {
        let mut prompter = prompter("y\n", false);
        assert!(matches!(
            prompter.confirm("hook", true),
            Err(InitError::NotInteractive { .. })
        ));
    }
}
