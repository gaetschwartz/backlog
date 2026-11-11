use camino::{Utf8Path, Utf8PathBuf};
use regex::Regex;

use super::{entry_shaped, is_entry_name};
use crate::dir::{CONFIG_FILE, DEFAULT_DIR_NAME};

fn fold(path: &Utf8Path) -> Utf8PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        Utf8PathBuf::from(path.as_str().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Backlogs {
    dirs: Vec<Utf8PathBuf>,
}

impl Backlogs {
    pub fn new(dirs: impl IntoIterator<Item = Utf8PathBuf>) -> Self {
        let mut unique: Vec<Utf8PathBuf> = Vec::new();
        for dir in dirs {
            if !unique.iter().any(|known| fold(known) == fold(&dir)) {
                unique.push(dir);
            }
        }
        Self { dirs: unique }
    }

    pub fn at(dir: &Utf8Path) -> Self {
        Self::new([dir.to_path_buf()])
    }

    pub fn dirs(&self) -> &[Utf8PathBuf] {
        &self.dirs
    }

    pub fn is_present(&self) -> bool {
        !self.dirs.is_empty()
    }

    pub fn is_dir(&self, path: &Utf8Path) -> bool {
        let folded = fold(path);
        self.dirs.iter().any(|dir| fold(dir) == folded) || path.join(CONFIG_FILE).is_file()
    }

    pub fn is_entry(&self, path: &Utf8Path) -> bool {
        path.file_name().is_some_and(is_entry_name) && path.parent().is_some_and(|p| self.is_dir(p))
    }

    pub fn targets_an_entry(&self, path: &Utf8Path) -> bool {
        path.file_name().is_some_and(entry_shaped)
            && path.parent().is_some_and(|parent| self.is_dir(parent))
    }

    pub fn targets(&self, path: &Utf8Path) -> bool {
        self.is_dir(path) || self.targets_an_entry(path)
    }

    pub fn mentioned_in(&self, text: &str) -> bool {
        let slashed = text.replace('\\', "/");
        let mut names: Vec<&str> = Vec::new();
        for dir in &self.dirs {
            if text.contains(dir.as_str()) || slashed.contains(&dir.as_str().replace('\\', "/")) {
                return true;
            }
            names.extend(dir.file_name());
        }
        if self.dirs.is_empty() {
            names.push(DEFAULT_DIR_NAME);
        }
        let alternation = names
            .iter()
            .map(|name| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|");
        Regex::new(&format!(
            r#"(^|[\s"'=/\\(,\[{{])(?:{alternation})([/\\\s"'*]|$)"#
        ))
        .is_ok_and(|pattern| pattern.is_match(text))
    }
}
