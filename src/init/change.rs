use std::fs;

use camino::{Utf8Path, Utf8PathBuf};

use super::error::InitError;
use super::files::{self, FileMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed,
    AlreadyUpToDate,
    Skipped(SkipReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Write {
        path: Utf8PathBuf,
        contents: String,
        mode: FileMode,
        replaces: bool,
    },
    Rename {
        from: Utf8PathBuf,
        to: Utf8PathBuf,
    },
    RemoveLink {
        path: Utf8PathBuf,
    },
    Remove {
        path: Utf8PathBuf,
    },
}

impl Change {
    pub fn write(path: &Utf8Path, contents: String, mode: FileMode, replaces: bool) -> Self {
        Self::Write {
            path: path.to_owned(),
            contents,
            mode,
            replaces,
        }
    }

    pub fn remove(path: &Utf8Path) -> Self {
        Self::Remove {
            path: path.to_owned(),
        }
    }

    pub fn rename(from: &Utf8Path, to: &Utf8Path) -> Self {
        Self::Rename {
            from: from.to_owned(),
            to: to.to_owned(),
        }
    }

    pub fn describe(&self, root: &Utf8Path) -> String {
        let shown = |path: &Utf8Path| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .as_str()
                .replace(std::path::MAIN_SEPARATOR, "/")
        };
        match self {
            Self::Write {
                path,
                replaces: true,
                ..
            } => format!("update {}", shown(path)),
            Self::Write {
                path,
                replaces: false,
                ..
            } => format!("create {}", shown(path)),
            Self::Rename { from, to } => format!("move {} to {}", shown(from), shown(to)),
            Self::RemoveLink { path } => format!("remove the symlink {}", shown(path)),
            Self::Remove { path } => format!("remove {}", shown(path)),
        }
    }

    pub fn apply(&self) -> Result<(), InitError> {
        match self {
            Self::Write {
                path,
                contents,
                mode,
                ..
            } => {
                files::write_atomic(path, contents.as_bytes(), *mode).map_err(files::io_error(path))
            }
            Self::Rename { from, to } => fs::rename(from, to).map_err(files::io_error(from)),
            Self::RemoveLink { path } => remove_link(path),
            Self::Remove { path } => fs::remove_file(path).map_err(files::io_error(path)),
        }
    }
}

#[cfg(unix)]
fn remove_link(path: &Utf8Path) -> Result<(), InitError> {
    fs::remove_file(path).map_err(files::io_error(path))
}

#[cfg(not(unix))]
fn remove_link(path: &Utf8Path) -> Result<(), InitError> {
    fs::remove_dir(path)
        .or_else(|_| fs::remove_file(path))
        .map_err(files::io_error(path))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeaturePlan {
    pub changes: Vec<Change>,
    pub skipped: Option<SkipReason>,
    pub detail: Option<String>,
}

impl FeaturePlan {
    pub fn up_to_date() -> Self {
        Self::default()
    }

    pub fn skipped(reason: SkipReason) -> Self {
        Self {
            changes: Vec::new(),
            skipped: Some(reason),
            detail: None,
        }
    }

    pub fn with_changes(changes: Vec<Change>) -> Self {
        Self {
            changes,
            skipped: None,
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: String) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn outcome(&self) -> Outcome {
        match (self.skipped, self.changes.is_empty()) {
            (Some(reason), _) => Outcome::Skipped(reason),
            (None, true) => Outcome::AlreadyUpToDate,
            (None, false) => Outcome::Changed,
        }
    }

    pub fn apply(&self) -> Result<Outcome, InitError> {
        for change in &self.changes {
            change.apply()?;
        }
        Ok(self.outcome())
    }

    pub fn extend(&mut self, other: Self) {
        self.changes.extend(other.changes);
        if self.skipped.is_none() {
            self.skipped = other.skipped;
        }
    }
}
