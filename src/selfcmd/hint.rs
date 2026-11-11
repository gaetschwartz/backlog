use std::ffi::OsStr;

use camino::{Utf8Path, Utf8PathBuf};

const HOME_VAR: &str = "HOME";
const LOCAL_APP_DATA_VAR: &str = "LOCALAPPDATA";
const UNIX_INSTALL_REL: &str = ".local/bin";
const WINDOWS_INSTALL_REL: &str = "Programs\\backlog\\bin";
const HOME_REFERENCE: &str = "$HOME";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    Posix,
    Windows,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHint {
    pub command: String,
    pub persist_in: Option<&'static str>,
}

impl Shell {
    pub fn detect(shell_var: Option<&str>) -> Self {
        if cfg!(windows) {
            return Self::Windows;
        }
        match shell_var.and_then(|path| path.rsplit('/').next()) {
            Some("zsh") => Self::Zsh,
            Some("bash") => Self::Bash,
            Some("fish") => Self::Fish,
            _ => Self::Posix,
        }
    }

    pub fn path_hint(self, dir: &Utf8Path, home: Option<&Utf8Path>) -> PathHint {
        let shown = match home.and_then(|home| dir.strip_prefix(home).ok()) {
            Some(rest) if !self.is_windows() => format!("{HOME_REFERENCE}/{rest}"),
            _ => dir.to_string(),
        };
        match self {
            Self::Bash => PathHint {
                command: format!("export PATH=\"{shown}:$PATH\""),
                persist_in: Some("~/.bashrc"),
            },
            Self::Zsh => PathHint {
                command: format!("export PATH=\"{shown}:$PATH\""),
                persist_in: Some("~/.zshrc"),
            },
            Self::Posix => PathHint {
                command: format!("export PATH=\"{shown}:$PATH\""),
                persist_in: Some("~/.profile"),
            },
            Self::Fish => PathHint {
                command: format!("fish_add_path {shown}"),
                persist_in: None,
            },
            Self::Windows => PathHint {
                command: format!("setx PATH \"%PATH%;{shown}\""),
                persist_in: None,
            },
        }
    }

    const fn is_windows(self) -> bool {
        matches!(self, Self::Windows)
    }
}

pub fn dir_on_path(dir: &Utf8Path, path_var: Option<&OsStr>) -> bool {
    let Some(path_var) = path_var else {
        return false;
    };
    let wanted = dunce::canonicalize(dir).ok();
    std::env::split_paths(path_var).any(|entry| {
        entry == dir.as_std_path()
            || (wanted.is_some() && dunce::canonicalize(&entry).ok() == wanted)
    })
}

pub fn default_install_dir() -> Option<Utf8PathBuf> {
    if cfg!(windows) {
        std::env::var(LOCAL_APP_DATA_VAR)
            .ok()
            .map(|base| Utf8PathBuf::from(base).join(WINDOWS_INSTALL_REL))
    } else {
        std::env::var(HOME_VAR)
            .ok()
            .map(|home| Utf8PathBuf::from(home).join(UNIX_INSTALL_REL))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_uses_the_users_shell_and_a_home_relative_path() {
        let home = Utf8Path::new("/home/ada");
        let dir = Utf8Path::new("/home/ada/.local/bin");
        if cfg!(windows) {
            return;
        }
        assert_eq!(
            Shell::detect(Some("/usr/bin/zsh")).path_hint(dir, Some(home)),
            PathHint {
                command: "export PATH=\"$HOME/.local/bin:$PATH\"".to_owned(),
                persist_in: Some("~/.zshrc")
            }
        );
        assert_eq!(
            Shell::detect(Some("/usr/bin/fish"))
                .path_hint(dir, Some(home))
                .command,
            "fish_add_path $HOME/.local/bin"
        );
    }

    #[test]
    fn the_windows_hint_is_a_setx_command() {
        let hint = Shell::Windows.path_hint(Utf8Path::new("C:\\bin"), None);
        assert_eq!(hint.command, "setx PATH \"%PATH%;C:\\bin\"");
    }

    #[test]
    fn a_directory_is_found_on_the_path() {
        let joined = std::env::join_paths(["/usr/bin", "/opt/tools"]).unwrap_or_default();
        assert!(dir_on_path(Utf8Path::new("/opt/tools"), Some(&joined)));
        assert!(!dir_on_path(Utf8Path::new("/opt/other"), Some(&joined)));
        assert!(!dir_on_path(Utf8Path::new("/opt/tools"), None));
    }
}
